import { useEffect, useRef } from "react";
import type { PlaybookMilestoneDto } from "@termloop/contract/current";
import { stepKind } from "../model/change-model.js";
import { stepFacts, type Fact, type NamedAgents } from "../model/workflow-facts.js";
import { stepLabel } from "../model/workflow-exits.js";
import { KindBadge } from "./StepKind.js";

/** One step below the flow, to read. Changing it is asked for. */
export function StepPanel(props: Readonly<{
  steps: readonly PlaybookMilestoneDto[];
  index: number;
  agents: NamedAgents;
  /** Absent for someone who may only look. */
  onAsk: (() => void) | null;
  onClose: () => void;
}>) {
  const { steps, index } = props;
  const step = steps[index]!;
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => heading.current?.focus(), [step.id]);
  return <section className="step-panel" aria-label="Selected step">
    <header>
      <h3 ref={heading} tabIndex={-1}>{stepLabel(steps, index)}</h3>
      <KindBadge kind={stepKind(step)} />
      <span className="step-tools">
        {props.onAsk ? <button type="button" className="button small" onClick={props.onAsk}>Ask to change this</button> : null}
        <button type="button" className="button quiet small" onClick={props.onClose}>Close</button>
      </span>
    </header>
    <FactList facts={stepFacts(steps, index, props.agents)} />
  </section>;
}

/** Facts with their labels in one column; where `before` is given, what was
    there is struck out. */
export function FactList(props: { facts: readonly (Fact & Readonly<{ before?: string }>)[] }) {
  return <dl className="facts">
    {props.facts.map((fact) => <div key={fact.label}>
      <dt>{fact.label}</dt>
      <dd className={fact.quoted ? "quoted" : undefined}>
        {fact.before === undefined ? null : <del><span className="visually-hidden">Before: </span>{fact.before}</del>}
        {fact.text ? fact.before === undefined ? fact.text : <ins><span className="visually-hidden">Now: </span>{fact.text}</ins> : null}
      </dd>
    </div>)}
  </dl>;
}
