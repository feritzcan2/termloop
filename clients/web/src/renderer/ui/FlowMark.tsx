import { providerMark, type FlowMark } from "../model/flow-tools.js";
import { GateIcon, Glyph } from "./icons.js";

const SPOKES = "M12 3v18M3 12h18M5.6 5.6l12.8 12.8M18.4 5.6 5.6 18.4M8.5 3.7l7 16.6M20.3 8.5l-16.6 7";
const line = { fill: "none", stroke: "currentColor", strokeWidth: 1.8, strokeLinecap: "round", strokeLinejoin: "round" } as const;

function drawing(mark: FlowMark): React.ReactNode {
  switch (mark) {
    case "github": return <path fill="currentColor" transform="scale(1.5)" d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27s1.36.09 2 .27c1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.01 8.01 0 0 0 16 8c0-4.42-3.58-8-8-8z" />;
    case "claude": return <path fill="none" stroke="#D97757" strokeWidth="2.5" strokeLinecap="round" d={SPOKES} />;
    case "codex": return <g fill="none" stroke="currentColor" strokeWidth="1.7">{[0, 60, 120].map((turn) => <rect key={turn} x="8.1" y="2.6" width="7.8" height="18.8" rx="3.9" transform={`rotate(${turn} 12 12)`} />)}</g>;
    case "slack": return <g fill="none" strokeWidth="4" strokeLinecap="round"><path stroke="#36C5F0" d="M9 3.5v0M3.5 9H9" /><path stroke="#2EB67D" d="M15 3.5V9M20.5 9v0" /><path stroke="#ECB22E" d="M15 15h5.5M15 20.5v0" /><path stroke="#E01E5A" d="M9 15v5.5M3.5 15v0" /></g>;
    case "newRelic": return <><path fill="#1CE783" d="M12 1l9.5 5.5v11L12 23l-4.5-2.6V13L2.5 10V6.5z" /><path fill="#1D252C" d="M12 7l4.5 2.6v5L12 17.3l-4.5-2.7v-5z" /></>;
    case "atlassian": return <><path fill="#2684FF" d="M7.4 11.2c-.3-.4-.8-.3-1 .1L1.6 21c-.2.5.1 1 .6 1h6.7c.2 0 .5-.1.6-.4 1.5-3 .6-7.5-2.1-10.4z" /><path fill="#1868DB" d="M11.3 2.3C8.6 6.6 8.8 11.3 10.5 14.8l3.2 6.5c.1.3.4.5.7.5h6.7c.5 0 .8-.6.6-1L12.3 2.3c-.2-.5-.7-.5-1 0z" /></>;
    case "commands": return <><rect x="2.5" y="4" width="19" height="16" rx="2.5" {...line} /><path d="m6.5 9 3.2 3-3.2 3M12.5 15.5h4.5" {...line} /></>;
    case "service": return <path d="M9 3v5M15 3v5M6 8h12v3.5a6 6 0 0 1-12 0zM12 17.5V21" {...line} />;
    case "agent": return <><rect x="4" y="8" width="16" height="12" rx="3" {...line} /><path d="M12 4v4M9 13v1.5M15 13v1.5" {...line} /></>;
  }
}

/** Decorative: whoever draws one writes what it stands for beside it. */
export function Mark(props: { mark: FlowMark }) {
  return <svg className="flow-mark" viewBox="0 0 24 24" width="24" height="24" aria-hidden="true" focusable="false">{drawing(props.mark)}</svg>;
}

const FACES = 6;

/** The colour of a name, the same one wherever it stands. */
export function nameColor(name: string): string {
  return `face-${[...name].reduce((sum, letter) => (sum * 31 + letter.codePointAt(0)!) % 9973, 7) % FACES}`;
}

/** Who does something, the same small face everywhere. Decorative: the name
    stands beside it. */
export function Face(props: { kind: "named" | "agent" | "person" | "termloop"; name: string }) {
  if (props.kind === "person") return <span className="face plain" aria-hidden="true"><Glyph name="person" /></span>;
  if (props.kind === "termloop") return <span className="face plain" aria-hidden="true"><GateIcon gate="deterministic" /></span>;
  if (props.kind === "agent") return <span className="face plain" aria-hidden="true"><Glyph name="agent" /></span>;
  const words = props.name.split(/[^\p{L}\p{N}]+/u).filter(Boolean);
  return <span className={`face ${nameColor(props.name)}`} aria-hidden="true" data-initials={words.length > 1 ? words[0]![0]!.toUpperCase() + words[1]![0]!.toUpperCase() : props.name.slice(0, 2)} />;
}

/** The mark of the program a Team agent runs on, where that is known. */
export function ProgramMark({ provider }: { provider: string | undefined }) {
  const mark = providerMark(provider);
  return mark === "agent" ? null : <span className="program-mark" title={mark === "claude" ? "Runs on Claude" : "Runs on Codex"}><Mark mark={mark} /></span>;
}
