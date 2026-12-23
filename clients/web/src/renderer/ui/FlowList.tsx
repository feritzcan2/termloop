import { useId } from "react";
import type { SideAction } from "../model/flow-actions.js";
import type { FlowTool } from "../model/flow-tools.js";
import { belowOf, type FixerView, type FlowScene, type StepView } from "../model/flow-view.js";
import { targetLabel, yesTarget } from "../model/workflow-exits.js";
import { routeHref } from "../state/route.js";
import type { FlowPicking } from "./FlowCanvas.js";
import { Mark } from "./FlowMark.js";
import { Node, nodeLabel, NodeText, StepSaid, ToolMark } from "./FlowParts.js";
import { Glyph } from "./icons.js";

/** The same, one below the other, for a phone: a box for each branch, and
    everything in the order it happens. */
export function FlowList(props: FlowPicking & Readonly<{ scene: FlowScene; label: string }>) {
  const { scene } = props;
  const [lane] = scene.lanes;
  const zones = scene.zones.map((zone, index) => ({ ...zone, views: scene.views.slice(Math.max(0, zone.from), scene.zones[index + 1]?.from ?? scene.views.length) }));
  return <div className="flow-list" role="group" aria-label={props.label}>
    {zones.map((zone, index) => <section key={zone.key} className={`flow-zone tone-${zone.tone}`}>
      <strong>{zone.name}</strong>
      {index === 0 ? <Node shape="start" tone="good" sign="github" label={`${lane!.name}, ${lane!.detail}. How changes travel`} pressed={props.startOpen} panelId={props.panelId} onSelect={props.onStart}><NodeText title={lane!.name} lines={[lane!.detail]} /></Node> : null}
      <ol className="flow-steps">{zone.views.map((view) => <li key={view.step.id}><ListStep view={view} flow={props} /></li>)}</ol>
    </section>)}
    <p className="flow-list-done"><Mark mark="tick" /><strong>Done</strong>{props.done ? <a href={routeHref({ view: "board", projectId: props.projectId, attentionOnly: false, layout: "list" })}>{props.done} {props.done === 1 ? "change" : "changes"}</a> : null}</p>
  </div>;
}

function ListStep(props: { view: StepView; flow: FlowPicking & Readonly<{ scene: FlowScene }> }) {
  const { view, flow } = props;
  const said = useId();
  const id = view.step.id;
  const working = flow.working.has(id);
  const { steps } = flow.scene;
  const at = steps.findIndex((step) => step.id === id);
  // The next one below is where a yes leads anyway.
  const jumps = view.yes?.kind === "missing" || (at >= 0 && (view.yes?.kind === "done" ? at < steps.length - 1 : view.yes?.kind === "step" && steps[at + 1]?.id !== flow.scene.views[view.yes.at]!.step.id));
  const items = (list: readonly (SideAction | FixerView)[]) => list.map((item, index) => <ListItem key={index} item={item} view={view} panelId={flow.panelId} onSelect={() => flow.onSelect(id)} />);
  return <>
    {view.waiting ? <p className="flow-word waiting">{view.waiting}</p> : null}
    <Node
      shape="wide" tone={view.tone} sign={view.sign} label={nodeLabel(view, working)} describedBy={said} pressed={view.selected} panelId={flow.panelId}
      onSelect={() => flow.onSelect(id)} mark={view.mark} working={working} badge={view.badge}
    >
      <NodeText title={view.title} lines={view.lines} mark={view.mark} />
      <SmallTools tools={view.tools} />
    </Node>
    <StepSaid id={said} view={view} />
    {items(view.yesActions)}
    {jumps ? <p className="flow-exit yes"><span className="flow-word yes">yes</span> goes to {targetLabel(steps, yesTarget(steps, at))}</p> : null}
    {view.no ? <p className="flow-exit no">
      <span className="flow-word no">{view.no.word}</span> <span>{view.no.fixer ? "the agent below tries first" : view.no.label.replace(/^[^:]*: /, "")}</span>
      {view.no.to.kind === "again" && !view.no.fixer && flow.onAfterNo ? <button type="button" className="flow-plus" aria-label={`Say what happens after a no at ${view.title}`} onClick={() => flow.onAfterNo!(id)}><Glyph name="add" /></button> : null}
    </p> : null}
    {items(belowOf(view))}
    {view.no?.fixer && view.no.to.kind !== "again" ? <p className="flow-exit no">{view.no.label}</p> : null}
  </>;
}

function ListItem(props: { item: SideAction | FixerView; view: StepView; panelId: string; onSelect: () => void }) {
  const { item, view } = props;
  const answer = "answer" in item ? item.answer : "no";
  const mark = "mark" in item ? item.mark : view.no?.fresh ? "added" : null;
  return <div className={`flow-list-item ${answer}`}>
    <Node shape="item" tone={answer === "yes" ? "good" : "no"} sign={item.sign} mark={mark} panelId={props.panelId} onSelect={props.onSelect} label={`${nodeLabel({ ...item, mark })}. After a ${answer} at ${view.title}`}>
      <NodeText title={item.title} lines={"back" in item && item.back ? [...item.lines, item.back] : item.lines} mark={mark} />
      <SmallTools tools={item.tools} />
    </Node>
  </div>;
}

function SmallTools(props: { tools: readonly FlowTool[] }) {
  return props.tools.length ? <span className="flow-list-tools" aria-hidden="true">{props.tools.map((tool, index) => <span key={index} title={tool.detail}><ToolMark tool={tool} /></span>)}</span> : null;
}
