import type { ReactNode } from "react";
import type { Attention, CurrentVerdict, GateKind, PullRequestView, StepState } from "../model/change-model.js";
import { formatElapsed, formatTimestamp, isAging } from "../model/duration.js";

const VERDICT_LABELS: Record<CurrentVerdict, string> = {
  passed: "Passed",
  waiting: "Waiting",
  blocked: "Blocked",
  evaluating: "Checking",
  pending: "Not checked yet",
  done: "Done",
};

const STEP_LABELS: Record<StepState, string> = {
  passed: "Passed",
  waiting: "Waiting",
  blocked: "Blocked",
  notReached: "Not reached",
  notRecorded: "No answer kept",
};

const GATE_LABELS: Record<GateKind, string> = {
  automatic: "Automatic gate",
  human: "Human gate",
  deterministic: "Deterministic check",
};

export function VerdictBadge(props: { verdict: CurrentVerdict }) {
  return <span className={`verdict verdict-${props.verdict}`}>
    <span className="verdict-dot" aria-hidden="true" />{VERDICT_LABELS[props.verdict]}
  </span>;
}

export function StepStateBadge(props: { state: StepState }) {
  return <span className={`verdict verdict-${props.state}`}>
    <span className="verdict-dot" aria-hidden="true" />{STEP_LABELS[props.state]}
  </span>;
}

export function GateBadge(props: { gate: GateKind; compact?: boolean }) {
  const label = GATE_LABELS[props.gate];
  return <span className={`gate gate-${props.gate}`} title={`Gate: ${label}`}>
    <GateGlyph gate={props.gate} />
    {props.compact ? <span className="visually-hidden">{label}</span> : <span>{label}</span>}
  </span>;
}

function GateGlyph(props: { gate: GateKind }) {
  const common = { width: 12, height: 12, viewBox: "0 0 12 12", "aria-hidden": true, focusable: false } as const;
  switch (props.gate) {
    case "human":
      return <svg {...common}><circle cx="6" cy="3.6" r="2.1" fill="currentColor" /><path d="M1.8 11c.3-2.6 2-4 4.2-4s3.9 1.4 4.2 4" fill="currentColor" /></svg>;
    case "deterministic":
      return <svg {...common}><path d="M2 6.3 4.7 9 10 3" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" /></svg>;
    default:
      return <svg {...common}><path d="M6 1 7.2 4.8 11 6 7.2 7.2 6 11 4.8 7.2 1 6 4.8 4.8Z" fill="currentColor" /></svg>;
  }
}

/** Elapsed time with the exact timestamp on hover; marked when aging. */
export function Elapsed(props: { since: number; now: number; prefix?: string }) {
  const aging = isAging(props.since, props.now);
  const elapsed = formatElapsed(props.since, props.now);
  return <time
    className={`elapsed${aging ? " aging" : ""}`}
    dateTime={new Date(props.since).toISOString()}
    title={formatTimestamp(props.since)}
  >{elapsed === "just now" ? elapsed : `${props.prefix ?? ""}${elapsed}`}</time>;
}

/** A pull request reference: a link only when the URL passed the https check,
    plain text otherwise. Opens in a new tab without an opener. */
export function PullRequestRef(props: { pullRequest: PullRequestView }) {
  const { ref, url } = props.pullRequest;
  if (!url) return <span className="pr-ref" title="Link withheld: not an https URL">{ref}</span>;
  return <a className="pr-ref" href={url} target="_blank" rel="noopener noreferrer nofollow">{ref}</a>;
}

export function AttentionNote(props: { attention: Attention }) {
  return <p className={`attention attention-${props.attention.kind}`}>
    <span className="attention-mark" aria-hidden="true">!</span>
    <span><span className="visually-hidden">Needs a person: </span>{props.attention.label}</span>
  </p>;
}

export function StatePanel(props: { tone?: "neutral" | "error"; title: string; children?: ReactNode; busy?: boolean }) {
  return <section className={`state-panel${props.tone === "error" ? " error" : ""}`} role={props.tone === "error" ? "alert" : "status"} aria-busy={props.busy || undefined}>
    {props.busy ? <span className="spinner" aria-hidden="true" /> : null}
    <h2>{props.title}</h2>
    {props.children}
  </section>;
}
