import type { ReactNode } from "react";
import type { Attention, CurrentVerdict, GateKind, PullRequestView, StepState } from "../model/change-model.js";
import type { ChangeFixView } from "../model/fixer-model.js";
import { formatElapsed, formatTimestamp, isAging } from "../model/duration.js";
import { OFF_WORDS } from "../model/off-change.js";
import type { NextActor } from "../model/next-actor.js";
import { GateIcon, Glyph, StatusIcon, type GlyphName } from "./icons.js";
import { MenuToggle, useServerTabs } from "./Shell.js";

const VERDICT_LABELS: Record<CurrentVerdict, string> = {
  passed: "Passed",
  waiting: "Waiting",
  blocked: "Blocked",
  evaluating: "Checking",
  pending: "Not checked yet",
  done: "Done",
  stopped: "Stopped: needs a person",
  closedUnmerged: "Closed without merging",
  off: OFF_WORDS,
};

const STEP_LABELS: Record<StepState, string> = {
  passed: "Passed",
  waiting: "Waiting",
  blocked: "Blocked",
  notReached: "Not reached",
  notRecorded: "No answer kept",
};

const GATE_LABELS: Record<GateKind, string> = {
  automatic: "Checked by an agent",
  human: "Needs approval",
  deterministic: "Checked by TermLoop",
};

export function verdictLabel(verdict: CurrentVerdict): string {
  return VERDICT_LABELS[verdict];
}

/** A status: a ring glyph that carries the colour, and a word. */
export function VerdictBadge(props: { verdict: CurrentVerdict; bare?: boolean; /** A person has to do something. */ asks?: boolean }) {
  return <span className={`status-chip status-${props.verdict}${props.bare ? " bare" : ""}${props.asks ? " asks" : ""}`} title={props.bare ? VERDICT_LABELS[props.verdict] : undefined}>
    <StatusIcon tone={props.verdict} />
    {props.bare ? <span className="visually-hidden">{VERDICT_LABELS[props.verdict]}</span> : VERDICT_LABELS[props.verdict]}
  </span>;
}

export function StepStateBadge(props: { state: StepState }) {
  return <span className={`status-chip status-${props.state}`}>
    <StatusIcon tone={props.state} />{STEP_LABELS[props.state]}
  </span>;
}

export function GateBadge(props: { gate: GateKind; compact?: boolean }) {
  const label = GATE_LABELS[props.gate];
  return <span className={`gate gate-${props.gate}${props.compact ? " compact" : ""}`} title={label}>
    <GateIcon gate={props.gate} />
    {props.compact ? <span className="visually-hidden">{label}</span> : <span>{label}</span>}
  </span>;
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
    plain text otherwise. Opens in a new tab without an opener. `short` shows
    only the number; its repository stays in the name and on hover. */
export function PullRequestRef(props: { pullRequest: PullRequestView; short?: boolean }) {
  const { ref, url } = props.pullRequest;
  const number = props.short ? /#\d+$/.exec(ref) : null;
  const shown = number ? <><span className="visually-hidden">{ref.slice(0, number.index)}</span>{number[0]}</> : ref;
  if (!url) return <span className="pr-ref" title={`${number ? `${ref}. ` : ""}Link withheld: not an https URL`}>{shown}</span>;
  return <a className="pr-ref" href={url} title={number ? ref : undefined} target="_blank" rel="noopener noreferrer nofollow">{shown}</a>;
}

export function AttentionNote(props: { attention: Attention }) {
  return <p className={`attention attention-${props.attention.kind}`}>
    <span className="attention-mark" aria-hidden="true"><Glyph name="attention" /></span>
    <span><span className="visually-hidden">Needs a person: </span>{props.attention.label}</span>
  </p>;
}

const ACTOR_GLYPHS: Record<NextActor["kind"], GlyphName> = { person: "person", agent: "agent", branch: "branch", server: "tick" };

/** Who a change waits for, in one cell of a list. */
export function NextActorCell(props: { actor: NextActor | null; children?: ReactNode }) {
  const { actor } = props;
  if (!actor) return <span className="next-actor" />;
  return <span className={`next-actor ${actor.kind}`} title={actor.label}>
    <Glyph name={ACTOR_GLYPHS[actor.kind]} /><span>{actor.kind === "person" ? <span className="visually-hidden">Needs a person: </span> : null}{actor.label}</span>{props.children}
  </span>;
}

/** Says in a list that an agent fixed, or is fixing, the pull request. */
export function FixChip(props: { fix: ChangeFixView }) {
  return <span className="chip fix-chip" title={props.fix.label}><StatusIcon tone={props.fix.tone} /><span className="chip-text">{props.fix.label}</span></span>;
}

export function StatePanel(props: { tone?: "neutral" | "error"; title: string; children?: ReactNode; busy?: boolean }) {
  return <section className={`state-panel${props.tone === "error" ? " error" : ""}`} role={props.tone === "error" ? "alert" : "status"} aria-busy={props.busy || undefined}>
    {props.busy ? <span className="spinner" aria-hidden="true" /> : null}
    <h2>{props.title}</h2>
    {props.children}
  </section>;
}

/** Something a view asked the server for. */
export type Loaded<T> = Readonly<{ kind: "loading" }> | Readonly<{ kind: "ready"; value: T }> | Readonly<{ kind: "failed"; message: string }>;

export function loadedFrom<T>(result: Readonly<{ ok: true; value: T }> | Readonly<{ ok: false; message: string }>): Loaded<T> {
  return result.ok ? { kind: "ready", value: result.value } : { kind: "failed", message: result.message };
}

export type Crumb = Readonly<{ label: string; href?: string }>;

/** The bar at the top of every page: where you are below the open row of the
    menu, and the view's tools. */
export function PageHead(props: { crumbs: readonly Crumb[]; children?: ReactNode }) {
  const last = props.crumbs.length - 1;
  const tabs = useServerTabs();
  return <header className="page-head">
    <MenuToggle />
    {tabs ?? (last < 0 ? null : <nav className="crumbs" aria-label="Breadcrumb">
      <ol>
        {props.crumbs.map((crumb, index) => <li key={`${index}:${crumb.label}`}>
          {index === last || !crumb.href
            ? <span aria-current={index === last ? "page" : undefined}>{crumb.label}</span>
            : <a href={crumb.href}>{crumb.label}</a>}
        </li>)}
      </ol>
    </nav>)}
    {props.children ? <div className="page-tools">{props.children}</div> : null}
  </header>;
}
