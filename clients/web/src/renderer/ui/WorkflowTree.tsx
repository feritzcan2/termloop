import type { ReactNode } from "react";
import type { CardAnswer } from "../model/line-changes.js";
import type { TreeBranch, TreeNode } from "../model/line-tree.js";
import { Act, Card, FixerCard, Leads, type LinesProps, type Pointing } from "./WorkflowCards.js";
import { Glyph } from "./icons.js";

type TreeProps = LinesProps & Readonly<{
  /** How a change was answered at a step; null for all changes. */
  answerOf: (stepId: string) => CardAnswer | null;
  /** Whether the line was gone along at all. */
  followed: boolean;
  /** In place of the steps where there are none. */
  empty: ReactNode;
  pointing: Pointing;
}>;

/** What follows something, as nested lists: a branch for each answer, the yes
    first, and in it what starts together. The styles draw the connectors. */
export function WorkflowTree(props: TreeProps & Readonly<{ branches: readonly TreeBranch[] }>) {
  const { branches, answerOf } = props;
  if (!branches.length) return null;
  const taken = ({ stepId, answer, gap }: TreeBranch) => !gap && props.followed && (!props.change || stepId === null || (answerOf(stepId)?.[answer] ?? false));
  return <ul className="line-ways" role="list">{branches.map((branch, index) => {
    const past = branches.slice(index + 1).some(taken);
    return <li key={index} className={`line-way${taken(branch) ? "" : " off"}${past ? " past" : ""}${branch.gap ? " gap" : ""}`}>
      {branch.word ? <span className="line-word">{branch.word}</span> : null}
      <ul className="line-leads" role="list">{branch.leads.map((node) => <li key={node.key} className="line-lead">
        <span className="line-tip" aria-hidden="true" />
        <div className="line-main"><Content {...props} node={node} /></div>
        <WorkflowTree {...props} branches={node.branches} />
      </li>)}</ul>
    </li>;
  })}</ul>;
}

function Content(props: TreeProps & Readonly<{ node: TreeNode }>) {
  const { node } = props;
  switch (node.kind) {
    case "step": return <>
      <Card {...props} card={node.card} answer={props.answerOf(node.card.step.id)} />
      {node.nothing ? <p className="line-nothing" title="Nothing is set up to follow a no">no <Glyph name="none" /><span className="visually-hidden">Nothing is done</span></p> : null}
    </>;
    case "action": return <Act {...props} stepId={node.stepId} action={node.action} />;
    case "fixer": return <FixerCard {...props} stepId={node.stepId} exit={node.exit} />;
    case "exit": return <p className="line-exit"><Leads exit={node.exit} pointing={props.pointing} /></p>;
    case "empty": return props.empty;
  }
}
