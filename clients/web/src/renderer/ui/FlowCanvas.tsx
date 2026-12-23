import { Fragment, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { FLOW_UNITS_PER_REM, flowLayout, linePath, tipPath, type FlowBox, type FlowLabel, type FlowLayout, type FlowLine, type LaidItem, type LaidStep, type LaidTool } from "../model/flow-layout.js";
import type { FlowTool } from "../model/flow-tools.js";
import { belowOf, layInput, type FixerView, type FlowScene, type StepView } from "../model/flow-view.js";
import type { SideAction } from "../model/flow-actions.js";
import type { ChangeMark } from "../model/workflow-proposal.js";
import { routeHref } from "../state/route.js";
import { Mark } from "./FlowMark.js";
import { MarkWord, Node, nodeLabel, NodeText, StepSaid, ToolMark, toolWord } from "./FlowParts.js";
import { Glyph } from "./icons.js";

const rem = (units: number) => `${units / FLOW_UNITS_PER_REM}rem`;
const place = (box: FlowBox): React.CSSProperties => ({ left: rem(box.x), top: rem(box.y), width: rem(box.width), height: rem(box.height) });
const spot = (point: Readonly<{ x: number; y: number }>): React.CSSProperties => ({ left: rem(point.x), top: rem(point.y) });

/** The smallest text is 13 units; below this it would be under 11 pixels. */
const FIT_LEAST = 11 / 13;
const FIT_MOST = 1.25;
export const ZOOM = { least: .5, most: 1.6, step: .15 } as const;

export type FlowPicking = Readonly<{
  panelId: string;
  onSelect: (id: string) => void;
  /** The start, which tells how changes travel. */
  onStart: () => void;
  startOpen: boolean;
  /** Null for someone who cannot ask for a change now. */
  onAfterNo: ((id: string) => void) | null;
  working: ReadonlySet<string>;
  projectId: string;
  done: number | null;
}>;

type CanvasProps = FlowPicking & Readonly<{
  scene: FlowScene;
  label: string;
  /** Null: fitted into the room there is. */
  zoom: number | null;
  /** How large it is drawn now, for whoever changes it. */
  scale: React.RefObject<number>;
}>;

/** The workflow as connected nodes on a canvas that scrolls and is dragged. */
export function FlowCanvas(props: CanvasProps) {
  const { scene, scale } = props;
  const canvas = useRef<HTMLDivElement>(null);
  const room = useRoom(canvas);
  const layout = useMemo(() => {
    const input = layInput(scene, props.done);
    const fits = flowLayout(input, room?.width ?? null);
    return room && fits.width > room.width ? flowLayout(input, room.width / FIT_LEAST) : fits;
  }, [scene, props.done, room?.width]);
  const fitted = room ? Math.max(FIT_LEAST, Math.min(FIT_MOST, room.width / layout.width, room.height / layout.height)) : 1;
  const drawn = props.zoom ?? fitted;
  useLayoutEffect(() => {
    const element = canvas.current;
    const by = drawn / scale.current;
    scale.current = drawn;
    if (!element || by === 1) return;
    // What was in the middle stays there.
    element.scrollLeft = (element.scrollLeft + element.clientWidth / 2) * by - element.clientWidth / 2;
    element.scrollTop = (element.scrollTop + element.clientHeight / 2) * by - element.clientHeight / 2;
  }, [drawn, scale]);
  // What was picked, or else the first thing a proposal changes, is in view.
  const looked = scene.views.find((view) => view.selected)?.step.id ?? (scene.views.some((view) => [view, ...view.yesActions, ...view.noActions].some(({ mark }) => mark)) ? "proposal" : null);
  useEffect(() => {
    if (looked === null) return;
    // After what opened beside it took its room.
    const frame = requestAnimationFrame(() => (canvas.current?.querySelector(".flow-steps .selected") ?? canvas.current?.querySelector(".flow-steps :is(.is-added, .is-changed, .is-removed)"))?.scrollIntoView?.({ inline: "nearest", block: "nearest" }));
    return () => cancelAnimationFrame(frame);
  }, [looked]);
  const { start } = layout;
  return <div className="flow" ref={canvas} role="group" aria-label={props.label} onPointerDown={(event) => drag(event, canvas.current!)}>
    <div className="flow-world" style={{ width: rem(layout.width), height: rem(layout.height), zoom: drawn }}>
      {layout.zones.map((zone, index) => <div key={scene.zones[index]!.key} className={`flow-zone tone-${scene.zones[index]!.tone}`} style={place(zone)}><strong title={scene.zones[index]!.name}>{scene.zones[index]!.name}</strong></div>)}
      <Lines layout={layout} views={scene.views} />
      <Node shape="start" tone="good" sign="github" label={`${scene.lanes[0]!.name}, ${scene.lanes[0]!.detail}. How changes travel`} pressed={props.startOpen} panelId={props.panelId} onSelect={props.onStart} style={place(start.box)} />
      <Label at={start.label} title={scene.lanes[0]!.name} lines={[scene.lanes[0]!.detail]} />
      <ol className="flow-steps">
        {scene.views.map((view, at) => <li key={view.step.id}><Step view={view} at={layout.steps[at]!} flow={props} /></li>)}
      </ol>
      <div className="flow-node done tone-good" style={place(layout.done.box)}><Mark mark="tick" /></div>
      <Label at={layout.done.label} title="Done" lines={[]}>{props.done ? <a href={routeHref({ view: "board", projectId: props.projectId, attentionOnly: false, layout: "list" })}>{props.done} {props.done === 1 ? "change" : "changes"}</a> : null}</Label>
      <div aria-hidden="true">
        {start.port ? <span className="flow-port yes" style={spot(start.port)} /> : null}
        {layout.steps.map((step, index) => <Fragment key={index}>
          {step.yesPort ? <span className="flow-port yes" style={spot(step.yesPort)} /> : null}
          {step.noPort ? <span className="flow-port no" style={spot(step.noPort)} /> : null}
        </Fragment>)}
        {layout.lines.flatMap((line, index) => line.kind === "tool" && line.curved ? [line.points[0]!, line.points.at(-1)!].map((point, end) => <span key={`${index}.${end}`} className="flow-joint" style={spot(point)} />) : [])}
        {layout.words.map((word, index) => <span key={index} className={`flow-word ${word.kind}`} style={place(word.box)} title={word.text}>{word.text}</span>)}
      </div>
    </div>
  </div>;
}

/** The words of a node that stand beside or below it. */
function Label(props: { at: FlowLabel; title: string; lines: readonly string[]; mark?: StepView["mark"]; beside?: "left" | "right"; onClick?: () => void; children?: React.ReactNode }) {
  const { at } = props;
  return <div className={`flow-label${props.beside ? ` ${props.beside}` : ""}${props.mark ? ` is-${props.mark}` : ""}`} style={place(at.box)} title={[props.title, ...props.lines].join("\n")} aria-hidden={props.children ? undefined : true} onClick={props.onClick}>
    <NodeText title={props.title} lines={props.lines} mark={props.mark ?? null} titleLines={at.titleLines} lineLines={at.lineLines} />
    {props.children}
  </div>;
}

function Step(props: { view: StepView; at: LaidStep; flow: CanvasProps }) {
  const { view, at, flow } = props;
  const said = useId();
  const id = view.step.id;
  const select = () => flow.onSelect(id);
  const working = flow.working.has(id);
  const label = at.label;
  const items = (list: readonly (SideAction | FixerView)[], places: readonly LaidItem[]) => list.map((item, index) => <Item key={index} item={item} at={places[index]!} view={view} panelId={flow.panelId} onSelect={select} />);
  const { end } = at;
  return <>
    <Node
      shape={label ? "small" : "wide"} tone={view.tone} sign={view.sign} label={nodeLabel(view, working)} describedBy={said} pressed={view.selected} panelId={flow.panelId}
      onSelect={select} mark={view.mark} working={working} badge={view.badge} style={place(at.box)}
    >
      {label ? null : <>{view.mark ? <Tag mark={view.mark} /> : null}<NodeText title={view.title} lines={view.lines} titleLines={at.titleLines} /></>}
    </Node>
    <StepSaid id={said} view={view} />
    {label ? <Label at={label} title={view.title} lines={view.lines} mark={view.mark} onClick={select} /> : null}
    <Tools tools={view.tools} at={at.tools} onSelect={select} />
    {at.waiting ? <span className="flow-word waiting" style={place(at.waiting)}>{view.waiting}</span> : null}
    {items(view.yesActions, at.above)}
    {at.noWord ? <span className="flow-word no" style={place(at.noWord)} aria-hidden="true">{view.no!.word}</span> : null}
    {end?.kind === "again" ? flow.onAfterNo
      ? <button type="button" className="flow-plus" style={place(end.box)} aria-label={`Say what happens after a no at ${view.title}`} title={`${view.no!.label}. Say what happens instead`} onClick={() => flow.onAfterNo!(id)}><Glyph name="add" /></button>
      : <span className="flow-again" style={place(end.box)} title={view.no!.label}><Glyph name="again" /></span> : null}
    {items(belowOf(view), at.below)}
    {end?.kind === "stop" ? <><span className="flow-stop" style={place(end.box)} title={view.no!.label}><Mark mark="stop" /></span>{end.label ? <span className="flow-word end" style={place(end.label)} aria-hidden="true">{view.no!.to.kind === "missing" ? "Step was removed" : "Stops for you"}</span> : null}</> : null}
  </>;
}

/** On the edge of a node whose words are inside. */
function Tag(props: { mark: ChangeMark }) {
  return <span className="flow-tag"><MarkWord mark={props.mark} /></span>;
}

/** Something a step has done after an answer. It opens its step, whose
    details have all of it. */
function Item(props: { item: SideAction | FixerView; at: LaidItem; view: StepView; panelId: string; onSelect: () => void }) {
  const { item, at, view } = props;
  const answer = "answer" in item ? item.answer : "no";
  const mark = "mark" in item ? item.mark : view.no?.fresh ? "added" : null;
  const inside = !at.label;
  return <>
    <Node
      shape={inside ? "item" : "own"} tone={answer === "yes" ? "good" : "no"} sign={item.sign} mark={mark} panelId={props.panelId} onSelect={props.onSelect} style={place(at.box)}
      label={`${nodeLabel({ ...item, mark })}. After a ${answer} at ${view.title}`}
    >
      {inside ? <>{"mark" in item && mark ? <Tag mark={mark} /> : null}<NodeText title={item.title} lines={item.lines} titleLines={at.titleLines} /></> : null}
    </Node>
    {at.label ? <Label at={at.label} title={item.title} lines={item.lines} mark={mark} beside={at.label.box.x < at.box.x ? "left" : "right"} onClick={props.onSelect} /> : null}
    <Tools tools={item.tools} at={at.tools} onSelect={props.onSelect} />
  </>;
}

/** What an agent can use, on dashed lines at its node. Its step says the same
    to a screen reader. */
function Tools(props: { tools: readonly FlowTool[]; at: readonly LaidTool[]; onSelect: () => void }) {
  return props.at.length ? <div className="flow-tools" aria-hidden="true" onClick={props.onSelect}>
    {props.at.map((at, index) => {
      const tool = props.tools[index]!;
      return <Fragment key={index}>
        <span className="flow-tool" style={place(at.circle)} title={tool.detail}><ToolMark tool={tool} /></span>
        <span className="flow-tool-name" style={place(at.name)} title={tool.detail}>{toolWord(tool)}</span>
      </Fragment>;
    })}
  </div> : null;
}

/** Whether a proposal adds or takes away what a line belongs to. */
function lineChange(line: FlowLine, views: readonly StepView[]): string {
  const view = views[line.step];
  if (!view) return views[0]?.mark === "added" ? " fresh" : "";
  if (line.item !== null) {
    const item = line.item.answer === "yes" ? view.yesActions[line.item.index] : belowOf(view)[line.item.index];
    if (item && "mark" in item) return item.mark === "added" ? " fresh" : item.mark === "removed" ? " gone" : "";
  }
  if (line.kind === "tool") return "";
  return (line.kind === "yes" ? view.freshYes : view.no?.fresh) ? " fresh" : "";
}

/** Only drawn: where each answer leads is also said at its step. */
function Lines(props: { layout: FlowLayout; views: readonly StepView[] }) {
  const { layout, views } = props;
  return <svg className="flow-lines" viewBox={`0 0 ${layout.width} ${layout.height}`} style={{ width: rem(layout.width), height: rem(layout.height) }} aria-hidden="true">
    {layout.lines.map((line, index) => {
      const change = lineChange(line, views);
      return <g key={index} className={`flow-line ${line.kind}${change}`}>
        <path d={linePath(line)} />
        {line.tip ? <path className="tip" d={tipPath(line)} /> : null}
      </g>;
    })}
  </svg>;
}

/** Moves the canvas with the mouse; a finger scrolls it anyway. */
function drag(start: React.PointerEvent, canvas: HTMLDivElement) {
  if (start.pointerType !== "mouse" || start.button !== 0 || (start.target as Element).closest("button, a, .flow-tools, .flow-label")) return;
  const from = { x: start.clientX + canvas.scrollLeft, y: start.clientY + canvas.scrollTop };
  // Text under the way is not selected.
  start.preventDefault();
  canvas.setPointerCapture(start.pointerId);
  canvas.classList.add("dragged");
  const move = (event: PointerEvent) => { canvas.scrollLeft = from.x - event.clientX; canvas.scrollTop = from.y - event.clientY; };
  const stop = () => {
    canvas.classList.remove("dragged");
    canvas.removeEventListener("pointermove", move);
    canvas.removeEventListener("lostpointercapture", stop);
  };
  canvas.addEventListener("pointermove", move);
  canvas.addEventListener("lostpointercapture", stop);
}

function pixelsPerUnit(): number {
  return (parseFloat(getComputedStyle(document.documentElement).fontSize) || FLOW_UNITS_PER_REM) / FLOW_UNITS_PER_REM;
}

/** The room for the flow in its units, with nothing open beside it: opening
    the details must not move what was picked. */
function useRoom(canvas: React.RefObject<HTMLDivElement | null>): Readonly<{ width: number; height: number }> | null {
  const [room, setRoom] = useState<Readonly<{ width: number; height: number }> | null>(null);
  useLayoutEffect(() => {
    const stage = canvas.current?.parentElement;
    if (!stage) return;
    const measure = () => {
      const unit = pixelsPerUnit();
      const [width, height] = [Math.floor(stage.clientWidth / unit), Math.floor(stage.clientHeight / unit)];
      setRoom((known) => width && height ? known?.width === width && known.height === height ? known : { width, height } : null);
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(stage);
    return () => observer.disconnect();
  }, [canvas]);
  return room;
}
