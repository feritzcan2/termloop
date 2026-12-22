import type { GateKind } from "../model/change-model.js";
import { Glyph, type GlyphName } from "./icons.js";

/** Who answers a step, in the same mark everywhere: an agent in a tinted
    square, a person in a circle, and a plain tick where TermLoop reads the
    answer itself. */

const KINDS: Record<GateKind, Readonly<{ word: string; hint: string; glyph: GlyphName }>> = {
  automatic: { word: "Agent", hint: "An agent answers", glyph: "agent" },
  human: { word: "Approval", hint: "Needs a person's approval", glyph: "person" },
  deterministic: { word: "Automatic", hint: "TermLoop reads it itself, no agent", glyph: "tick" },
};

export function KindMark(props: { kind: GateKind; working?: boolean }) {
  return <span className={`kind-mark kind-${props.kind}${props.working ? " working" : ""}`} aria-hidden="true"><Glyph name={KINDS[props.kind].glyph} /></span>;
}

export function KindBadge(props: { kind: GateKind; working?: boolean }) {
  const { word, hint } = KINDS[props.kind];
  return <span className="kind-badge" title={hint}>
    <KindMark {...props} />
    <span>{props.working ? <><span className="visually-hidden">{word}, </span>Working</> : word}</span>
  </span>;
}

export function kindHint(kind: GateKind): string {
  return KINDS[kind].hint;
}
