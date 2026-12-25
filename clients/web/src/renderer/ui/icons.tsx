import type { CurrentVerdict, GateKind, StepState } from "../model/change-model.js";

/** Small hand-drawn glyphs for this dashboard. All decorative: callers put
    the meaning in text next to them. */

const BOX = { width: 14, height: 14, viewBox: "0 0 14 14", "aria-hidden": true, focusable: false } as const;

export type StatusTone = CurrentVerdict | StepState | "error";

/** A status ring: its fill and stroke say how far a step has come. */
export function StatusIcon(props: { tone: StatusTone }) {
  switch (props.tone) {
    case "passed":
    case "done":
      return <svg {...BOX} className={`status-icon tone-${props.tone}`}>
        <circle cx="7" cy="7" r="6" fill="currentColor" />
        <path d="M4.3 7.2 6.1 9l3.6-3.8" fill="none" stroke="var(--surface)" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
      </svg>;
    case "waiting":
      return <svg {...BOX} className="status-icon tone-waiting">
        <circle cx="7" cy="7" r="5.5" fill="none" stroke="currentColor" strokeWidth="1.5" />
        <path d="M7 3.2a3.8 3.8 0 0 1 0 7.6Z" fill="currentColor" />
      </svg>;
    case "blocked":
      return <svg {...BOX} className="status-icon tone-blocked">
        <circle cx="7" cy="7" r="6" fill="currentColor" />
        <path d="M4.2 7h5.6" stroke="var(--surface)" strokeWidth="1.7" strokeLinecap="round" />
      </svg>;
    case "stopped":
      return <svg {...BOX} className="status-icon tone-stopped">
        <circle cx="7" cy="7" r="5.5" fill="none" stroke="currentColor" strokeWidth="1.5" />
        <rect x="4.8" y="4.8" width="4.4" height="4.4" rx=".8" fill="currentColor" />
      </svg>;
    case "error":
      return <svg {...BOX} className="status-icon tone-error">
        <path d="M7 1.7 12.9 12H1.1Z" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinejoin="round" />
        <path d="M7 5.5v3M7 10.2v.1" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
      </svg>;
    case "evaluating":
      return <svg {...BOX} className="status-icon tone-evaluating">
        <circle cx="7" cy="7" r="5.5" fill="none" stroke="currentColor" strokeWidth="1.5" strokeDasharray="2.4 1.9" />
        <circle cx="7" cy="7" r="2" fill="currentColor" />
      </svg>;
    case "closedUnmerged":
      return <svg {...BOX} className="status-icon tone-closedUnmerged">
        <circle cx="7" cy="7" r="5.5" fill="none" stroke="currentColor" strokeWidth="1.5" />
        <path d="M5 5l4 4M9 5 5 9" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
      </svg>;
    case "off":
      return <svg {...BOX} className="status-icon tone-off">
        <circle cx="7" cy="7" r="5.5" fill="none" stroke="currentColor" strokeWidth="1.5" />
        <path d="M3.2 10.8 10.8 3.2" stroke="currentColor" strokeWidth="1.5" />
      </svg>;
    case "notRecorded":
      return <svg {...BOX} className="status-icon tone-notRecorded">
        <circle cx="7" cy="7" r="5.5" fill="none" stroke="currentColor" strokeWidth="1.5" />
        <path d="M4.5 7h5" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
      </svg>;
    default:
      return <svg {...BOX} className={`status-icon tone-${props.tone}`}>
        <circle cx="7" cy="7" r="5.5" fill="none" stroke="currentColor" strokeWidth="1.5" strokeDasharray="1.2 2.1" strokeLinecap="round" />
      </svg>;
  }
}

export function GateIcon(props: { gate: GateKind }) {
  switch (props.gate) {
    case "human":
      return <svg {...BOX} className="gate-icon"><circle cx="7" cy="4.4" r="2.3" fill="none" stroke="currentColor" strokeWidth="1.2" /><path d="M2.6 12.2c.4-2.6 2.2-4 4.4-4s4 1.4 4.4 4" fill="none" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" /></svg>;
    case "deterministic":
      return <svg {...BOX} className="gate-icon"><rect x="2" y="2" width="10" height="10" rx="2.5" fill="none" stroke="currentColor" strokeWidth="1.2" /><path d="M4.7 7.1 6.3 8.7 9.4 5.4" fill="none" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" strokeLinejoin="round" /></svg>;
    default:
      return <svg {...BOX} className="gate-icon"><path d="M7 1.8 8.3 5.7 12.2 7 8.3 8.3 7 12.2 5.7 8.3 1.8 7 5.7 5.7Z" fill="none" stroke="currentColor" strokeWidth="1.2" strokeLinejoin="round" /></svg>;
  }
}

export type GlyphName = "chevron" | "close" | "less" | "overview" | "attention" | "board" | "list" | "branch" | "person" | "pullRequest" | "sun" | "moon" | "auto" | "signOut" | "key" | "add" | "agent" | "people" | "workflow" | "again" | "tick" | "comment" | "channel" | "panel" | "settings" | "health" | "server" | "none" | "returns" | "read" | "run" | "write";

export function Glyph(props: { name: GlyphName }) {
  const stroke = { fill: "none", stroke: "currentColor", strokeWidth: 1.2, strokeLinecap: "round", strokeLinejoin: "round" } as const;
  switch (props.name) {
    case "chevron":
      return <svg {...BOX}><path d="M4.6 5.4 7 3l2.4 2.4M4.6 8.6 7 11l2.4-2.4" {...stroke} /></svg>;
    case "overview":
      return <svg {...BOX}><rect x="2" y="2" width="4.2" height="4.2" rx="1" {...stroke} /><rect x="7.8" y="2" width="4.2" height="4.2" rx="1" {...stroke} /><rect x="2" y="7.8" width="4.2" height="4.2" rx="1" {...stroke} /><rect x="7.8" y="7.8" width="4.2" height="4.2" rx="1" {...stroke} /></svg>;
    case "attention":
      return <svg {...BOX}><circle cx="7" cy="7" r="5.5" {...stroke} /><path d="M7 4.2v3.4M7 9.7v.1" {...stroke} /></svg>;
    case "board":
      return <svg {...BOX}><rect x="1.8" y="2.2" width="3" height="9.6" rx=".9" {...stroke} /><rect x="5.5" y="2.2" width="3" height="6.6" rx=".9" {...stroke} /><rect x="9.2" y="2.2" width="3" height="8.2" rx=".9" {...stroke} /></svg>;
    case "list":
      return <svg {...BOX}><path d="M2.2 3.5h9.6M2.2 7h9.6M2.2 10.5h9.6" {...stroke} /></svg>;
    case "branch":
      return <svg {...BOX}><circle cx="4" cy="3.2" r="1.4" {...stroke} /><circle cx="4" cy="10.8" r="1.4" {...stroke} /><circle cx="10" cy="5" r="1.4" {...stroke} /><path d="M4 4.6v4.8M10 6.4c0 2.2-2.4 2.4-6 3" {...stroke} /></svg>;
    case "person":
      return <svg {...BOX}><circle cx="7" cy="5" r="2.3" {...stroke} /><path d="M2.8 12c.5-2.3 2.2-3.5 4.2-3.5s3.7 1.2 4.2 3.5" {...stroke} /></svg>;
    case "pullRequest":
      return <svg {...BOX}><circle cx="3.8" cy="3.2" r="1.4" {...stroke} /><circle cx="3.8" cy="10.8" r="1.4" {...stroke} /><circle cx="10.2" cy="10.8" r="1.4" {...stroke} /><path d="M3.8 4.6v4.8M10.2 9.4V5.6c0-1-.6-1.6-1.6-1.6H6.4m1.3-1.3L6.4 4l1.3 1.3" {...stroke} /></svg>;
    case "sun":
      return <svg {...BOX}><circle cx="7" cy="7" r="2.4" {...stroke} /><path d="M7 1.6v1.2M7 11.2v1.2M1.6 7h1.2M11.2 7h1.2M3.2 3.2l.8.8M10 10l.8.8M3.2 10.8l.8-.8M10 4l.8-.8" {...stroke} /></svg>;
    case "moon":
      return <svg {...BOX}><path d="M11.6 8.6A5 5 0 0 1 5.4 2.4a5 5 0 1 0 6.2 6.2Z" {...stroke} /></svg>;
    case "auto":
      return <svg {...BOX}><circle cx="7" cy="7" r="5.2" {...stroke} /><path d="M7 1.8a5.2 5.2 0 0 1 0 10.4Z" fill="currentColor" /></svg>;
    case "signOut":
      return <svg {...BOX}><path d="M8.2 2.2H3.4c-.7 0-1.2.5-1.2 1.2v7.2c0 .7.5 1.2 1.2 1.2h4.8M6.4 7h5.8M10.2 4.8 12.4 7l-2.2 2.2" {...stroke} /></svg>;
    case "add":
      return <svg {...BOX}><path d="M7 2.5v9M2.5 7h9" {...stroke} /></svg>;
    case "health":
      return <svg {...BOX}><path d="M1.4 7.4h2.5l1.6-3.8 2.8 7 1.6-3.2h2.7" {...stroke} /></svg>;
    case "server":
      return <svg {...BOX}><path d="M2 2.2h10v4H2zM2 7.8h10v4H2zM4.2 4.2h.01M4.2 9.8h.01" {...stroke} /></svg>;
    case "agent":
      return <svg {...BOX}><rect x="2.4" y="4.4" width="9.2" height="7" rx="1.8" {...stroke} /><path d="M7 2v2.4M5.3 7.4v.6M8.7 7.4v.6" {...stroke} /></svg>;
    case "people":
      return <svg {...BOX}><circle cx="5.2" cy="5" r="2" {...stroke} /><path d="M1.6 11.6c.4-2 1.8-3 3.6-3s3.2 1 3.6 3M9 3.2a2 2 0 0 1 0 3.7M10.4 8.9c1.1.4 1.8 1.3 2 2.7" {...stroke} /></svg>;
    case "workflow":
      return <svg {...BOX}><rect x="1.8" y="1.8" width="5.4" height="3.2" rx=".9" {...stroke} /><rect x="1.8" y="9" width="5.4" height="3.2" rx=".9" {...stroke} /><path d="M4.5 5v4M7.2 10.6h2.6c.9 0 1.6-.7 1.6-1.6V5c0-.9-.7-1.6-1.6-1.6H8.4" {...stroke} /></svg>;
    case "again":
      return <svg {...BOX}><path d="M11.6 7a4.6 4.6 0 1 1-1.5-3.4M11.8 1.9v2.5H9.3" {...stroke} /></svg>;
    case "close":
      return <svg {...BOX}><path d="M3.2 3.2l7.6 7.6M10.8 3.2l-7.6 7.6" {...stroke} /></svg>;
    case "less":
      return <svg {...BOX}><path d="M2.5 7h9" {...stroke} /></svg>;
    case "tick":
      return <svg {...BOX}><path d="M3 7.4 5.8 10.2 11 4.4" {...stroke} /></svg>;
    case "comment":
      return <svg {...BOX}><path d="M3.4 2.6h7.2c.8 0 1.4.6 1.4 1.4v4.2c0 .8-.6 1.4-1.4 1.4H7l-2.6 2.2V9.6h-1C2.6 9.6 2 9 2 8.2V4c0-.8.6-1.4 1.4-1.4Z" {...stroke} /></svg>;
    case "channel":
      return <svg {...BOX}><path d="M5.6 2.2 4.4 11.8M9.6 2.2 8.4 11.8M2.6 5h9.2M2.2 9h9.2" {...stroke} /></svg>;
    case "panel":
      return <svg {...BOX}><rect x="1.8" y="2.4" width="10.4" height="9.2" rx="1.6" {...stroke} /><path d="M5.4 2.4v9.2" {...stroke} /></svg>;
    case "settings":
      return <svg {...BOX}><path d="M1.8 4.2h5M10.4 4.2h1.8M1.8 9.8h1.8M7.2 9.8h5" {...stroke} /><circle cx="8.6" cy="4.2" r="1.7" {...stroke} /><circle cx="5.4" cy="9.8" r="1.7" {...stroke} /></svg>;
    case "returns":
      return <svg {...BOX}><path d="M4.8 3.2 2.2 5.8l2.6 2.6M2.2 5.8h6.2a3 3 0 0 1 0 6H6.2" {...stroke} /></svg>;
    case "read":
      return <svg {...BOX}><path d="M1.4 7S3.4 3.2 7 3.2 12.6 7 12.6 7 10.6 10.8 7 10.8 1.4 7 1.4 7Z" {...stroke} /><circle cx="7" cy="7" r="1.6" {...stroke} /></svg>;
    case "run":
      return <svg {...BOX}><rect x="1.6" y="2.4" width="10.8" height="9.2" rx="1.6" {...stroke} /><path d="m4 5.4 1.8 1.7L4 8.8M7.4 8.9h2.4" {...stroke} /></svg>;
    case "write":
      return <svg {...BOX}><path d="m2.4 11.6.6-2.6 6.3-6.3a1.4 1.4 0 0 1 2 2L5 11Z" {...stroke} /></svg>;
    case "none":
      return <svg {...BOX}><circle cx="7" cy="7" r="4.6" {...stroke} /><path d="m3.8 10.2 6.4-6.4" {...stroke} /></svg>;
    case "key":
      return <svg {...BOX}><circle cx="4.6" cy="9.4" r="2.6" {...stroke} /><path d="M6.5 7.5 11.8 2.2M9.6 4.4l1.6 1.6M10.9 3.1l1.3 1.3" {...stroke} /></svg>;
  }
}
