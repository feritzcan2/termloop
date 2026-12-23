import { Fragment, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { PlaybookDto, PlaybookJobDto } from "@termloop/contract/current";
import type { PathFacts } from "../model/change-history.js";
import { pathSentence, pathWords, type ChangePath } from "../model/change-path.js";
import type { FlowChanges } from "../model/flow-changes.js";
import type { FlowLane, FlowStop } from "../model/flow-path.js";
import { flowItem, flowViews, type StepView } from "../model/flow-view.js";
import { addRequest, jobsAfter, type SideAction } from "../model/flow-words.js";
import { stepName } from "../model/workflow-exits.js";
import type { NamedAgents } from "../model/workflow-facts.js";
import { DONE_RADIUS, FLOW_UNITS_PER_REM, flowLayout, hangPath, linePath, NODE_RADIUS, noPath, type FlowBox, type FlowHang, type FlowLayout, type FlowLine, type FlowMerge, type FlowNo, type FlowPlace } from "../model/workflow-flow.js";
import type { ProposedFlow } from "../model/workflow-proposal.js";
import { routeHref } from "../state/route.js";
import { ADD_WIDTH_REM, AddButton, AddPopover } from "./FlowAdd.js";
import { ActionNode, CheckCard, DoneMark, MarkWord, NoLabel, Station, StepCard, Unmatched, Waiting } from "./FlowParts.js";
import { useMediaQuery } from "./hooks.js";
import { Glyph } from "./icons.js";
import { PathFactLines } from "./PathFacts.js";
import type { Loaded } from "./parts.js";

const rem = (units: number) => `${units / FLOW_UNITS_PER_REM}rem`;
const place = (box: FlowBox) => ({ left: rem(box.x), top: rem(box.y), width: rem(box.width), height: rem(box.height) });
/** Below this width a list is easier to read than a drawing. */
const PHONE = "(max-width: 640px)";

type FlowProps = Readonly<{
  playbook: PlaybookDto;
  /** Draws this proposal instead, marking what it changes. */
  proposed: ProposedFlow | null;
  agents: NamedAgents;
  path: ChangePath;
  changes: FlowChanges | null;
  /** Steps whose agent, or whose fixer, is at work now. */
  working: ReadonlySet<string>;
  selected: string | null;
  panelId: string;
  onSelect: (id: string) => void;
  /** Null for someone who cannot ask for a change now. */
  add: Readonly<{ jobs: Loaded<readonly PlaybookJobDto[]>; onRequest: (request: string) => void }> | null;
  facts: PathFacts;
  /** Has the history counted; null for someone who may not, or not now. */
  onFind: (() => void) | null;
  /** Beside the sentence above the flow. */
  children?: React.ReactNode;
}>;

/** The workflow as branches: a line for each, the steps on the line where a
    change is at that point, and a curve for every merge. */
export function WorkflowFlow(props: FlowProps) {
  const { agents, changes, proposed } = props;
  const now = props.path;
  // A proposal says anew how changes go on.
  const path = useMemo(() => proposed ? { ...now, kind: proposed.playbook.changePath ?? null } : now, [now, proposed]);
  // Where answers lead is said about the steps there will be.
  const { milestones: steps, projectId } = proposed?.playbook ?? props.playbook;
  const flow = useMemo(() => flowViews({ steps, proposed, agents, path, changes, selected: props.selected }), [steps, proposed, agents, path, changes, props.selected]);
  const { drawn, views } = flow;

  const [adding, setAdding] = useState<Readonly<{ id: string; opener: HTMLButtonElement }> | null>(null);
  const addAt = props.add && adding ? drawn.findIndex((step) => step.id === adding.id) : -1;
  // Only behind a step that is there now, and not while a proposal is shown.
  const canAdd = props.add !== null && proposed === null;
  const popover = (style?: React.CSSProperties) => canAdd && addAt >= 0 ? <AddPopover
    key={adding!.id} after={stepName(drawn[addAt]!)} jobs={props.add!.jobs} opener={adding!.opener} {...(style ? { style } : {})}
    offers={props.add!.jobs.kind === "ready" ? jobsAfter(props.add!.jobs.value, steps, addAt, flow.lanes, flow.stops) : []}
    onPick={(request) => { setAdding(null); props.add!.onRequest(request ?? addRequest(drawn[addAt]!)); }}
    onClose={() => setAdding(null)}
  /> : null;
  const addButton = (at: number, style?: React.CSSProperties) => canAdd ? <AddButton
    after={stepName(drawn[at]!)} open={addAt === at} {...(style ? { style } : {})}
    onToggle={(opener) => setAdding(addAt === at ? null : { id: drawn[at]!.id, opener })}
  /> : null;

  const drawing: DrawingProps = { ...props, projectId, views, lanes: flow.lanes, stops: flow.stops, popover, addButton, addAt: canAdd ? addAt : -1, onScroll: () => { if (adding) setAdding(null); } };
  const phone = useMediaQuery(PHONE);
  return <>
    <div className="flow-top">
      <p>{proposed && now.kind !== path.kind ? <><MarkWord mark="changed" /> <del><span className="visually-hidden">Before: </span>{pathWords(now.kind)}.</del> </> : null}{pathSentence(path, flow.branches)}{changes?.astray ? <> <a href={routeHref({ view: "board", projectId, attentionOnly: true, layout: "list" })}>{changes.astray} stopped at a step that was removed</a></> : null}</p>
      {props.children}
      <PathFactLines facts={props.facts} path={path} chosen={now.kind !== null} branches={flow.branches} onFind={proposed && path.kind !== now.kind ? null : props.onFind} />
      {changes?.unmatched.map((pull) => <Unmatched key={pull.number} pull={pull} projectId={projectId} />)}
    </div>
    {phone ? <FlowList {...drawing} /> : <FlowDrawing {...drawing} />}
  </>;
}

type DrawingProps = FlowProps & Readonly<{
  projectId: string;
  views: readonly StepView[];
  lanes: readonly FlowLane[];
  stops: readonly FlowStop[];
  popover: (style?: React.CSSProperties) => React.ReactNode;
  addButton: (at: number, style?: React.CSSProperties) => React.ReactNode;
  addAt: number;
  onScroll: () => void;
}>;

function FlowDrawing(props: DrawingProps) {
  const { views, lanes, stops, projectId, proposed } = props;
  const canvas = useRef<HTMLDivElement>(null);
  const room = useRoom(canvas);
  const layout = useMemo(() => flowLayout(views.map((view, at) => flowItem(view, stops[at]!)), lanes, room), [views, lanes, stops, room]);
  const chosen = layout.places[views.findIndex((view) => view.selected)];
  useScrolledTo(canvas, chosen && (chosen.kind === "card" ? chosen.box : chosen.label));
  const label = proposed ? "Workflow as proposed" : "Workflow";
  const gap = layout.gaps[props.addAt];
  return <div className="flow-frame">
    <div className="flow" ref={canvas} role="group" aria-label={label} onScroll={props.onScroll}>
      <div className="flow-canvas" style={{ width: rem(layout.width), height: rem(layout.height) }}>
        <Lines layout={layout} lanes={lanes} views={views} proposed={proposed} />
        {lanes.map((lane, index) => lane.kind === "second" ? null : <p key={lane.key} className={`flow-lane ${lane.kind}`} style={{ left: rem(layout.lanes[index]!.x), top: rem(layout.lanes[index]!.y) }} title={`${lane.name} ${lane.detail}`.trim()}><strong>{lane.name}</strong>{lane.detail ? <span> {lane.detail}</span> : null}</p>)}
        {layout.start ? <span className={`flow-node tone-${lanes[0]!.tone}`} style={{ left: rem(layout.start.x), top: rem(layout.start.y) }} /> : null}
        <ol className="flow-steps">
          {views.map((view, at) => <li key={view.step.id}>
            <Placed view={view} at={layout.places[at]!} tone={lanes[stops[at]!.lane]!.tone} flow={props} />
            {view.mark === "removed" ? null : props.addButton(at, { left: rem(layout.gaps[at]!.x), top: rem(layout.gaps[at]!.y) })}
          </li>)}
        </ol>
        <DoneMark count={props.changes?.done ?? null} projectId={projectId} style={{ left: rem(layout.done.x), top: rem(layout.done.y - DONE_RADIUS) }} />
      </div>
    </div>
    {gap ? props.popover(besideGap(gap.x, gap.y, canvas.current?.scrollLeft ?? 0, room ?? layout.width)) : null}
  </div>;
}

/** Under the + it belongs to, and inside the page. */
function besideGap(x: number, y: number, scrolled: number, room: number): React.CSSProperties {
  const width = ADD_WIDTH_REM * FLOW_UNITS_PER_REM;
  const left = x - scrolled / pixelsPerUnit() - 24;
  return { left: rem(Math.max(0, Math.min(left, room - width))), top: rem(y + 20) };
}

function Placed(props: { view: StepView; at: FlowPlace; tone: string; flow: DrawingProps }) {
  const { view, at, flow } = props;
  const picking = { panelId: flow.panelId, onSelect: () => flow.onSelect(view.step.id) };
  const shared = { view, projectId: flow.projectId, working: flow.working.has(view.step.id), ...picking };
  const hung = (hang: FlowHang | null | undefined, actions: readonly SideAction[]) => hang?.sides.map((side, index) => <ActionNode key={`${actions[index]!.answer}-${actions[index]!.kind}-${index}`} view={view} action={actions[index]!} titleLines={side.titleLines} detailLines={side.detailLines} style={place(side.box)} {...picking} />);
  const no = (way: FlowNo | null) => way && view.no ? <><NoLabel no={view.no} fresh={view.freshNo} lines={way.lines} style={place(way.box)} />{hung(way.hang, view.noActions)}</> : null;
  const jump = at.yes?.jump ? <p className="flow-jump" aria-hidden="true" title={view.jump!} style={{ ...place(at.yes.jump.box), WebkitLineClamp: at.yes.jump.lines }}>{view.jump}</p> : null;
  if (at.kind === "card") return <>
    <StepCard {...shared} titleLines={at.titleLines} compact={at.compact} style={place(at.box)} />
    {no(at.no)}{hung(at.yes, view.yesActions)}{jump}
  </>;
  return <>
    {at.wait ? <Waiting view={view} projectId={flow.projectId} style={place(at.wait)} /> : null}
    {at.check ? <><CheckCard {...shared} titleLines={at.check.titleLines} style={place(at.check.box)} />{no(at.check.no)}</> : null}
    <Station view={view} tone={props.tone} titleLines={at.titleLines} {...stationStyle(at)} {...picking} />
    {no(at.no)}{hung(at.yes, view.yesActions)}{jump}
  </>;
}

/** The button spans the mark and the name below, or above, it. */
function stationStyle({ node, label }: FlowMerge): Readonly<Record<"style" | "node" | "label", React.CSSProperties>> {
  const edge = NODE_RADIUS + 3;
  const box = { x: label.x, y: Math.min(label.y, node.y - edge), right: Math.max(label.x + label.width, node.x + edge), bottom: Math.max(label.y + label.height, node.y + edge) };
  return {
    style: place({ x: box.x, y: box.y, width: box.right - box.x, height: box.bottom - box.y }),
    node: { left: rem(node.x - box.x), top: rem(node.y - box.y) },
    label: place({ ...label, x: label.x - box.x, y: label.y - box.y }),
  };
}

/** Whether the proposal adds or takes away a stretch, or leaves it. */
function lineChange(line: FlowLine, views: readonly StepView[], proposed: ProposedFlow | null): string {
  if (!proposed) return "";
  const mark = (at: number) => views[at]?.mark;
  if (mark(line.after) === "removed" || mark(line.after + 1) === "removed") return " gone";
  return (line.after < 0 ? mark(0) === "added" : proposed.newExits.has(`${views[line.after]!.step.id}:yes`)) ? " fresh" : "";
}

/** Only drawn: where each answer leads is also written on its step. */
function Lines(props: { layout: FlowLayout; lanes: readonly FlowLane[]; views: readonly StepView[]; proposed: ProposedFlow | null }) {
  const { layout, lanes, views, proposed } = props;
  return <div className="flow-lines" aria-hidden="true">
    <svg viewBox={`0 0 ${layout.width} ${layout.height}`} style={{ width: rem(layout.width), height: rem(layout.height) }}>
      {lanes.map((lane, index) => lane.kind === "branch" ? <path key={lane.key} className={`flow-line lane tone-${lane.tone}`} d={`M${layout.lanes[index]!.line} ${layout.lanes[index]!.y}H${layout.lanes[index]!.y === layout.done.y ? layout.done.x : layout.width - 2}`} /> : null)}
      {layout.lines.map((line, index) => <path key={index} className={`flow-line tone-${lanes[line.lane]!.tone}${line.dotted ? " dotted" : ""}${line.after >= 0 && !views[line.after]!.onward ? " passed" : ""}${lineChange(line, views, proposed)}`} d={linePath(line)} />)}
      {layout.places.map((at, index) => {
        const no = (at.kind === "merge" ? at.check?.no : null) ?? at.no;
        return <Fragment key={at.id}>
          {no ? <g className={views[index]!.freshNo ? "fresh" : undefined}><path className="flow-stem" d={noPath(no)} />{no.hang ? <path className="flow-stem" d={hangPath(no.hang)} /> : null}</g> : null}
          {at.yes ? <path className="flow-stem" d={hangPath(at.yes)} /> : null}
        </Fragment>;
      })}
    </svg>
    {layout.places.map((at, index) => at.kind === "card" && views[index]!.mark !== "removed" ? <span key={at.id} className="flow-word yes" style={{ left: rem(at.box.x + at.box.width + 16), top: rem(at.box.y + 8) }}>yes</span> : null)}
  </div>;
}

/** The same, one below the other, for a phone: a line in the colour of the
    branch a change is on, and everything in the order it happens. */
function FlowList(props: DrawingProps) {
  const { views, lanes, stops, projectId } = props;
  return <div className="flow-list" role="group" aria-label={props.proposed ? "Workflow as proposed" : "Workflow"}>
    {views.length ? <Stretch lane={lanes[0]!}><ListStart lane={lanes[0]!} /></Stretch> : null}
    <ol>
      {views.map((view, at) => {
        const stop = stops[at]!;
        const lane = lanes[stop.lane]!;
        const picking = { panelId: props.panelId, onSelect: () => props.onSelect(view.step.id) };
        const shared = { view, projectId, working: props.working.has(view.step.id), ...picking };
        const actions = (list: readonly SideAction[]) => list.length ? <div className="flow-list-actions">{list.map((action, index) => <ActionNode key={index} view={view} action={action} {...picking} />)}</div> : null;
        const no = view.no ? <div className="flow-list-no"><NoLabel no={view.no} fresh={view.freshNo} />{view.no.back ? <Glyph name="again" /> : null}</div> : null;
        const next = <>
          {actions(view.yesActions)}
          {view.jump ? <p className="flow-jump" aria-hidden="true">{view.jump}</p> : null}
          {view.mark === "removed" ? null : props.addButton(at)}
          {props.addAt === at ? props.popover() : null}
        </>;
        if (stop.kind === "card") return <li key={view.step.id}><Stretch lane={lane}>
          <StepCard {...shared} />
          {no}{actions(view.noActions)}
          {view.mark !== "removed" ? <span className="flow-word yes" aria-hidden="true">yes</span> : null}
          {next}
        </Stretch></li>;
        const waits = (view.here > 0 && !view.check) || view.releases.length > 0;
        return <li key={view.step.id}>
          {waits ? <Stretch lane={lanes[stop.from]!}><Waiting view={view} projectId={projectId} /></Stretch> : null}
          {view.check ? <Stretch lane={lanes[stop.via!]!}><CheckCard {...shared} />{no}{actions(view.noActions)}</Stretch> : null}
          <Stretch lane={lane}>
            <Station view={view} tone={lane.tone} {...picking} />
            {view.check ? null : <>{no}{actions(view.noActions)}</>}
            {next}
          </Stretch>
        </li>;
      })}
    </ol>
    <DoneMark count={props.changes?.done ?? null} projectId={projectId} />
  </div>;
}

/** A piece of the way on one branch. */
function Stretch(props: { lane: FlowLane; children: React.ReactNode }) {
  return <div className={`flow-stretch tone-${props.lane.tone}${props.lane.kind === "second" ? " dotted" : ""}`}>{props.children}</div>;
}

function ListStart(props: { lane: FlowLane }) {
  return <p className="flow-list-start"><span className="flow-node" /><strong>{props.lane.name}</strong>{props.lane.detail ? <span> {props.lane.detail}</span> : null}</p>;
}

function pixelsPerUnit(): number {
  return (parseFloat(getComputedStyle(document.documentElement).fontSize) || FLOW_UNITS_PER_REM) / FLOW_UNITS_PER_REM;
}

/** How wide the flow may be, in the layout's units. */
function useRoom(canvas: React.RefObject<HTMLDivElement | null>): number | null {
  const [room, setRoom] = useState<number | null>(null);
  useLayoutEffect(() => {
    const element = canvas.current;
    if (!element) return;
    const measure = () => setRoom(element.clientWidth ? Math.floor(element.clientWidth / pixelsPerUnit()) : null);
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, [canvas]);
  return room;
}

/** Keeps the selected step in view, by moving only the flow sideways. */
function useScrolledTo(canvas: React.RefObject<HTMLDivElement | null>, box: Pick<FlowBox, "x" | "width"> | undefined) {
  const [x, width] = [box?.x, box?.width];
  useEffect(() => {
    const element = canvas.current;
    if (!element || x === undefined || width === undefined) return;
    const unit = pixelsPerUnit();
    const margin = 48;
    const left = Math.max(0, x - margin) * unit;
    const right = (x + width + margin) * unit - element.clientWidth;
    if (element.scrollLeft > left) element.scrollLeft = left;
    else if (element.scrollLeft < right) element.scrollLeft = right;
  }, [canvas, x, width]);
}
