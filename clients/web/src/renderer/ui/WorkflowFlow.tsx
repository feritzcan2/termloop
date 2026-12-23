import { Fragment, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { PlaybookDto, PlaybookJobDto } from "@termloop/contract/current";
import type { PathFacts } from "../model/change-history.js";
import { pathSentence, pathWords, type ChangePath } from "../model/change-path.js";
import type { FlowChanges } from "../model/flow-changes.js";
import { flowPath, type FlowLane } from "../model/flow-path.js";
import { addRequest, answererName, cardNotes, checkWords, jobsAfter, mergeWords, noWords, saidOf, yesGoesOn } from "../model/flow-words.js";
import { stepName } from "../model/workflow-exits.js";
import type { NamedAgents } from "../model/workflow-facts.js";
import { DONE_RADIUS, FLOW_UNITS_PER_REM, flowLayout, linePath, type FlowBox, type FlowItem, type FlowLayout, type FlowLine, type FlowPlace } from "../model/workflow-flow.js";
import type { ProposedFlow } from "../model/workflow-proposal.js";
import { routeHref } from "../state/route.js";
import { ADD_WIDTH_REM, AddButton, AddPopover } from "./FlowAdd.js";
import { ChangeRows, CheckCard, DoneMark, MergeButton, MarkWord, MergeWords, NoBox, Unmatched, releaseLines, StepCard, type StepView } from "./FlowParts.js";
import { useMediaQuery } from "./hooks.js";
import { PathFactLines } from "./PathFacts.js";
import type { Loaded } from "./parts.js";

const rem = (units: number) => `${units / FLOW_UNITS_PER_REM}rem`;
const place = (box: FlowBox) => ({ left: rem(box.x), top: rem(box.y), width: rem(box.width), height: rem(box.height) });
const ROWS_SHOWN = 3;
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
  const drawn = proposed?.drawn ?? steps;
  const flow = useMemo(() => flowPath(drawn, path, new Set([...proposed?.marks ?? []].flatMap(([id, mark]) => mark === "removed" ? [id] : []))), [drawn, path, proposed]);

  const views = useMemo(() => drawn.map((step, at): StepView => {
    const index = steps.findIndex((value) => value.id === step.id);
    const stop = flow.stops[at]!;
    const mark = proposed?.marks.get(step.id) ?? null;
    const merge = stop.kind === "merge" ? index < 0 ? { title: stepName(step), notes: [] } : mergeWords(steps, index, stop, flow.lanes, path) : null;
    const here = changes?.at.get(step.id) ?? [];
    const releases = merge && stop.branch !== null && index >= 0 && stop.from !== stop.lane ? changes?.releases.get(stop.branch) ?? [] : [];
    const carried = new Set(releases.flatMap((release) => release.carries.map((change) => change.taskId)));
    const listed = here.filter((change) => change.tone === "needs" || !carried.has(change.taskId));
    const inChips = (change: typeof listed[number]) => merge !== null && change.tone !== "needs" && (stop.via === null || change.proven === true);
    // A later pull request is a place of its own, beside the way out of it.
    const shown = stop.via === null ? listed.slice(0, ROWS_SHOWN) : [false, true].flatMap((chips) => listed.filter((change) => inChips(change) === chips).slice(0, ROWS_SHOWN));
    return {
      step, mark, selected: step.id === props.selected,
      said: index < 0 ? "Removed by the proposal." : saidOf(steps, index, agents),
      answerer: answererName(step, agents), title: merge?.title ?? stepName(step),
      notes: merge?.notes ?? (index < 0 ? [] : cardNotes(steps, index, flow.lanes[stop.lane])),
      no: merge || index < 0 ? null : noWords(steps, index, agents),
      check: stop.via === null || index < 0 ? null : checkWords(steps, index, path),
      freshNo: proposed?.newExits.has(`${step.id}:no`) ?? false,
      onward: index < 0 || yesGoesOn(steps, index),
      rows: shown.filter((change) => !inChips(change)), chips: shown.filter(inChips), more: listed.length - shown.length, releases,
    };
  }), [drawn, steps, flow, path, proposed, changes, agents, props.selected]);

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
  stops: ReturnType<typeof flowPath>["stops"];
  popover: (style?: React.CSSProperties) => React.ReactNode;
  addButton: (at: number, style?: React.CSSProperties) => React.ReactNode;
  addAt: number;
  onScroll: () => void;
}>;

function FlowDrawing(props: DrawingProps) {
  const { views, lanes, stops, projectId, proposed } = props;
  const canvas = useRef<HTMLDivElement>(null);
  const room = useRoom(canvas);
  const layout = useMemo(() => flowLayout(views.map((view, at): FlowItem => ({
    ...stops[at]!, title: view.title, notes: view.notes, no: view.no, check: view.check, rows: view.rows, more: view.more > 0,
    chips: view.chips.length > 0, releases: view.releases.map(releaseLines), marked: view.mark !== null,
  })), lanes, room), [views, lanes, stops, room]);
  const chosen = layout.places[views.findIndex((view) => view.selected)];
  useScrolledTo(canvas, chosen && (chosen.kind === "card" ? chosen.box : { x: chosen.node.x, width: chosen.beside.width }));
  const label = proposed ? "Workflow as proposed" : "Workflow";
  const gap = layout.gaps[props.addAt];
  return <div className="flow-frame">
    <div className="flow" ref={canvas} role="group" aria-label={label} onScroll={props.onScroll}>
      <div className="flow-canvas" style={{ width: rem(layout.width), height: rem(layout.height) }}>
        <Lines layout={layout} lanes={lanes} views={views} proposed={proposed} />
        {lanes.map((lane, index) => <p key={lane.key} className={`flow-lane ${lane.kind}`} style={{ left: rem(layout.lanes[index]!.x), top: rem(layout.lanes[index]!.y) }} title={`${lane.name} ${lane.detail}`.trim()}><strong>{lane.name}</strong>{lane.detail ? <span> {lane.detail}</span> : null}</p>)}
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
  const select = () => flow.onSelect(view.step.id);
  if (at.kind === "merge") return <>
    {at.check ? <CheckCard view={view} fitted={at.check} style={place(at.check.box)} /> : null}
    {at.check?.rows ? <ChangeRows view={view} projectId={flow.projectId} lineCounts={at.check.rowLines} style={{ left: rem(at.check.rows.x), top: rem(at.check.rows.y), width: rem(at.check.rows.width) }} /> : null}
    <MergeButton view={view} tone={props.tone} panelId={flow.panelId} onSelect={select} style={{ left: rem(at.node.x), top: rem(at.node.y) }} />
    <MergeWords view={view} projectId={flow.projectId} fitted={at} style={{ left: rem(at.beside.x), top: rem(at.beside.y), width: rem(at.beside.width) }} />
  </>;
  return <>
    <StepCard view={view} fitted={at} compact={at.compact} working={flow.working.has(view.step.id)} panelId={flow.panelId} onSelect={select} style={place(at.box)} />
    {at.no && view.no ? <NoBox no={view.no} fresh={view.freshNo} lineCounts={at.no.lineCounts} style={place(at.no.box)} /> : null}
    {at.rows ? <ChangeRows view={view} projectId={flow.projectId} lineCounts={at.rowLines} style={{ left: rem(at.rows.x), top: rem(at.rows.y), width: rem(at.rows.width) }} /> : null}
  </>;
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
      {layout.places.map((at, index) => at.kind === "card" && at.no ? <g key={at.id} className={views[index]!.freshNo ? "fresh" : undefined}>
        <path className="flow-arrow no" d={arrow(at.no.down, at.box.y + at.box.height + 3, at.no.box.y - 3)} />
        {at.no.up === null ? null : <path className="flow-arrow back" d={arrow(at.no.up, at.no.box.y - 3, at.box.y + at.box.height + 3)} />}
      </g> : null)}
    </svg>
    {layout.places.map((at, index) => {
      if (at.kind !== "card" || views[index]!.mark === "removed") return null;
      const middle = (at.box.y + at.box.height + (at.no?.box.y ?? 0)) / 2;
      return <Fragment key={at.id}>
        {views[index]!.onward ? <span className="flow-word yes" style={{ left: rem(layout.gaps[index]!.x), top: rem(layout.gaps[index]!.y - 21) }}>yes</span> : null}
        {at.no ? <span className="flow-word no" style={{ left: rem(at.no.down + 17), top: rem(middle) }}>no</span> : null}
        {at.no?.up ? <span className="flow-word back" style={{ left: rem(at.no.up - 38), top: rem(middle) }}>asks again</span> : null}
      </Fragment>;
    })}
  </div>;
}

function arrow(x: number, from: number, to: number): string {
  const head = Math.sign(from - to) * 5;
  return `M${x} ${from}V${to}M${x - 4} ${to + head}L${x} ${to}L${x + 4} ${to + head}`;
}

/** The same, one below the other, for a phone. */
function FlowList(props: DrawingProps) {
  const { views, lanes, stops, projectId } = props;
  return <div className="flow-list" role="group" aria-label={props.proposed ? "Workflow as proposed" : "Workflow"}>
    {views.length ? <LaneHead lane={lanes[0]!} /> : null}
    <ol>
      {views.map((view, at) => {
        const stop = stops[at]!;
        const lane = lanes[stop.lane]!;
        const second = stop.via === null ? null : lanes[stop.via]!;
        const select = () => props.onSelect(view.step.id);
        return <li key={view.step.id}>
          {second ? <LaneHead lane={second} /> : null}
          {stop.kind === "merge" ? <>
            {view.check ? <><CheckCard view={view} /><ChangeRows view={view} projectId={projectId} /></> : null}
            <div className="flow-list-merge">
              <MergeButton view={view} tone={lane.tone} panelId={props.panelId} onSelect={select} />
              <MergeWords view={view} projectId={projectId} />
            </div>
            {stop.from !== stop.lane ? <LaneHead lane={lane} /> : null}
          </> : <>
            <StepCard view={view} working={props.working.has(view.step.id)} panelId={props.panelId} onSelect={select} />
            {view.no ? <div className="flow-list-no"><span className="flow-word no" aria-hidden="true">no</span><NoBox no={view.no} fresh={view.freshNo} />{view.no.back ? <span className="flow-word back" aria-hidden="true">asks again</span> : null}</div> : null}
            <ChangeRows view={view} projectId={projectId} />
          </>}
          <div className="flow-list-next">
            {view.mark === "removed" ? null : props.addButton(at)}
            {stop.kind === "card" && view.onward && view.mark !== "removed" ? <span className="flow-word yes" aria-hidden="true">yes</span> : null}
          </div>
          {props.addAt === at ? props.popover() : null}
        </li>;
      })}
    </ol>
    <DoneMark count={props.changes?.done ?? null} projectId={projectId} />
  </div>;
}

function LaneHead(props: { lane: FlowLane }) {
  return <p className={`flow-list-lane tone-${props.lane.tone}`}><strong>{props.lane.name}</strong>{props.lane.detail ? <span> {props.lane.detail}</span> : null}</p>;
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
