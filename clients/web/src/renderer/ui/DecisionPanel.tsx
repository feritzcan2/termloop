import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import type { ChangeView } from "../model/change-model.js";
import { decisionChoices, decisionFor, planDecision, type DecisionPlan } from "../model/decision-plan.js";
import { DECISION_REASON_MAX_BYTES, reasonBytes, reasonProblem, type DecisionKind, type DecisionOutcome, type PositionDecision } from "../state/decision.js";

/** What a full-scope session hands the change detail to decide with. */
export type DecisionControls = Readonly<{
  decide: (decision: PositionDecision) => Promise<DecisionOutcome>;
  /** False while the connection is down: controls stay visible, disabled. */
  connected: boolean;
}>;

/** The result of pressing the confirm button. `invalid` never reached the
    transport. */
export type SendResult = DecisionOutcome | Readonly<{ kind: "invalid"; message: string }>;

/** Sends a planned decision unless its reason is not acceptable. Pure apart
    from `decide`, so the rules are testable without a DOM. */
export async function sendDecision(
  change: ChangeView,
  plan: DecisionPlan,
  reason: string,
  decide: DecisionControls["decide"],
): Promise<SendResult> {
  const problem = reasonProblem(reason);
  if (problem) return { kind: "invalid", message: problem };
  try {
    return await decide(decisionFor(change, plan, reason));
  } catch {
    return { kind: "disconnected", message: "The decision could not be sent. It may or may not have been recorded; check the change once it refreshes." };
  }
}

/** Whether the change moved since the dialog was opened for it. */
function moved(change: ChangeView, plan: DecisionPlan): boolean {
  const basis = change.decisionBasis;
  return !basis || basis.playbookRevision !== plan.playbookRevision || basis.passedMilestoneCount !== plan.fromPassedMilestoneCount;
}

type Opened = Readonly<{ kind: DecisionKind; plan: DecisionPlan }>;

/** The admin's hand-given decisions for one change. Rendered only for a
    session the server reported as full scope. */
export function DecisionPanel(props: { change: ChangeView; controls: DecisionControls; initial?: Opened }) {
  const { change, controls } = props;
  const choices = decisionChoices(change);
  const [opened, setOpened] = useState<Opened | null>(props.initial ?? null);
  const [sendBackTo, setSendBackTo] = useState<number>(choices.sendBackTargets.at(-1)?.passedMilestoneCount ?? 0);
  const [notice, setNotice] = useState<Readonly<{ tone: "ok" | "error"; text: string }> | null>(null);
  const openerRef = useRef<HTMLButtonElement | null>(null);
  const [restoreFocus, setRestoreFocus] = useState(false);
  const selectId = useId();
  const headingId = useId();

  // Back to the button that opened the dialog once it has closed.
  useEffect(() => {
    if (!restoreFocus) return;
    setRestoreFocus(false);
    openerRef.current?.focus();
  }, [restoreFocus]);

  const here = change.steps[change.decisionBasis?.passedMilestoneCount ?? -1]?.title;
  const anything = choices.pass || choices.recheck || choices.sendBackTargets.length > 0;
  if (!anything) return null;

  const open = (kind: DecisionKind, target: HTMLButtonElement) => {
    const plan = planDecision(change, kind, kind === "sendBack" ? sendBackTo : undefined);
    if (!plan) return;
    openerRef.current = target;
    setNotice(null);
    setOpened({ kind, plan });
  };
  const close = (result: Readonly<{ tone: "ok" | "error"; text: string }> | null) => {
    setOpened(null);
    setNotice(result);
    setRestoreFocus(true);
  };
  const disabled = !controls.connected || opened !== null;
  const validTarget = choices.sendBackTargets.some((target) => target.passedMilestoneCount === sendBackTo)
    ? sendBackTo
    : choices.sendBackTargets.at(-1)?.passedMilestoneCount ?? 0;

  return <section className="detail-section decide" aria-labelledby={headingId}>
    <h3 id={headingId} className="section-title">Decide by hand</h3>
    <p className="quiet decide-intro">Recorded with your name and reason, for everyone who can see this change.{change.independent && here ? ` This is about "${here}".` : ""}{controls.connected ? "" : " Not connected to the server right now."}</p>
    <div className="decide-actions">
      {choices.pass ? <button type="button" className="button" disabled={disabled} onClick={(event) => open("pass", event.currentTarget)}>
        Pass this step…
      </button> : null}
      {choices.recheck ? <button type="button" className="button" disabled={disabled} onClick={(event) => open("recheck", event.currentTarget)}>
        Re-check this step…
      </button> : null}
      {choices.sendBackTargets.length ? <span className="decide-sendback">
        <label htmlFor={selectId} className="visually-hidden">Send back to</label>
        <select id={selectId} value={validTarget} disabled={disabled} onChange={(event) => setSendBackTo(Number(event.target.value))}>
          {choices.sendBackTargets.map((target) => <option key={target.passedMilestoneCount} value={target.passedMilestoneCount}>{target.label}</option>)}
        </select>
        <button type="button" className="button" disabled={disabled} onClick={(event) => { setSendBackTo(validTarget); open("sendBack", event.currentTarget); }}>
          Send back…
        </button>
      </span> : null}
    </div>
    {notice ? <p className={notice.tone === "ok" ? "decide-done" : "access-error"} role={notice.tone === "ok" ? "status" : "alert"}>{notice.text}</p> : null}
    {opened ? <DecisionDialog
      key={`${opened.kind}:${opened.plan.toPassedMilestoneCount}`}
      change={change}
      plan={opened.plan}
      decide={controls.decide}
      connected={controls.connected}
      onCancel={() => close(null)}
      onDone={(text) => close({ tone: "ok", text })}
    /> : null}
  </section>;
}

/** The confirm step: names the change and the move, asks for a reason, and
    sends only from its confirm button (Enter in the reason adds a line;
    Escape cancels). */
export function DecisionDialog(props: {
  change: ChangeView;
  plan: DecisionPlan;
  decide: DecisionControls["decide"];
  connected: boolean;
  onCancel: () => void;
  onDone: (message: string) => void;
  initialReason?: string;
  initialError?: string;
}) {
  const { change, plan } = props;
  const [reason, setReason] = useState(props.initialReason ?? "");
  const [error, setError] = useState<string | null>(props.initialError ?? null);
  const [busy, setBusy] = useState(false);
  const [touched, setTouched] = useState(false);
  const reasonRef = useRef<HTMLTextAreaElement>(null);
  const titleId = useId();
  const reasonId = useId();
  const countId = useId();
  const errorId = useId();
  const stale = moved(change, plan);
  const bytes = reasonBytes(reason);
  const problem = reasonProblem(reason);

  useEffect(() => { reasonRef.current?.focus(); }, []);

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key !== "Escape") return;
    // Keep the dashboard's own Escape (back to the board) from also firing.
    event.preventDefault();
    event.stopPropagation();
    if (!busy) props.onCancel();
  };

  const confirm = () => {
    if (busy) return;
    setTouched(true);
    if (problem) { setError(problem); reasonRef.current?.focus(); return; }
    setBusy(true);
    setError(null);
    void sendDecision(change, plan, reason, props.decide).then((result) => {
      setBusy(false);
      if (result.kind === "recorded") {
        props.onDone(`Recorded: ${plan.title}. The change shows the server's record once it refreshes.`);
        return;
      }
      setError(result.message);
    });
  };

  return <div className="decide-dialog" role="dialog" aria-modal="false" aria-labelledby={titleId} onKeyDown={onKeyDown}>
    <h4 id={titleId}>{plan.title}?</h4>
    <dl className="path-facts decide-facts">
      <div><dt>Change</dt><dd>{plan.changeTitle}</dd></div>
      <div><dt>Now at</dt><dd>{plan.from}</dd></div>
      <div><dt>After</dt><dd>{plan.to}</dd></div>
    </dl>
    <ul className="decide-effects">{plan.effects.map((effect) => <li key={effect}>{effect}</li>)}</ul>
    {stale ? <p className="access-error" role="alert">This change moved since you opened this. Cancel and review it again.</p> : null}
    <label htmlFor={reasonId} className="decide-label">Reason (required)</label>
    <textarea
      id={reasonId}
      ref={reasonRef}
      className="decide-reason"
      rows={3}
      required
      maxLength={DECISION_REASON_MAX_BYTES}
      value={reason}
      disabled={busy}
      aria-invalid={touched && problem ? true : undefined}
      aria-describedby={`${countId}${error ? ` ${errorId}` : ""}`}
      onChange={(event) => setReason(event.target.value)}
    />
    <p id={countId} className={`field-hint${bytes > DECISION_REASON_MAX_BYTES ? " over" : ""}`}>{bytes} / {DECISION_REASON_MAX_BYTES} bytes. Enter adds a line.</p>
    {error ? <p id={errorId} className="access-error" role="alert">{error}</p> : null}
    <div className="decide-buttons">
      <button type="button" className={`button ${plan.tone}`} disabled={busy || stale || !props.connected} aria-busy={busy || undefined} onClick={confirm}>
        {busy ? "Sending…" : plan.confirmLabel}
      </button>
      <button type="button" className="button" disabled={busy} onClick={props.onCancel}>Cancel</button>
    </div>
  </div>;
}
