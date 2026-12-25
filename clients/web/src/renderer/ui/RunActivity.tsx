import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { formatDuration } from "../model/duration.js";
import type { ActivityEntryView, ActivityView } from "../model/run-activity.js";
import { useNow } from "./hooks.js";
import { StatusIcon, type StatusTone } from "./icons.js";

/** So near to the end counts as being there. */
const NEAR_PX = 48;

/** What an agent says and does, the newest last. While it works the page stays
    at the end, unless the reader scrolled away from it. */
export function RunActivity(props: { activity: ActivityView; over: boolean; /** What came of it. */ end: Readonly<{ label: string; tone: StatusTone }> }) {
  const { activity, over } = props;
  const place = useRef<HTMLElement>(null);
  const follows = useRef(!over);
  const page = () => place.current?.closest("main");
  useEffect(() => {
    const box = page();
    if (!box) return;
    const look = () => { follows.current = box.scrollHeight - box.scrollTop - box.clientHeight < NEAR_PX; };
    box.addEventListener("scroll", look, { passive: true });
    return () => box.removeEventListener("scroll", look);
  }, []);
  useLayoutEffect(() => {
    const box = page();
    if (box && follows.current) box.scrollTop = box.scrollHeight;
  }, [activity]);
  const course = activity.entries.length > 0;
  return <section className="detail-section" aria-labelledby="run-activity" ref={place}>
    <h3 id="run-activity" className="section-title">{!course && !over ? "Now" : over ? "What it did" : "What it does"}</h3>
    {activity.leftOut ? <p className="quiet run-left-out">{activity.leftOut} older {activity.leftOut === 1 ? "entry is" : "entries are"} not shown.</p> : null}
    <ol className="run-activity">
      {activity.entries.map((entry) => <Entry key={entry.key} entry={entry} onUnfold={() => { follows.current = false; }} />)}
      {activity.now ? <li className="run-now"><StatusIcon tone="evaluating" /><p>{activity.now.words}…</p>{activity.now.sinceEpochMs === null ? null : <Elapsed since={activity.now.sinceEpochMs} />}</li>
        : over && course ? <li className="run-now"><StatusIcon tone={props.end.tone} /><p>{props.end.label}</p></li> : null}
    </ol>
  </section>;
}

function Entry({ entry, onUnfold }: { entry: ActivityEntryView; onUnfold: () => void }) {
  const [open, setOpen] = useState(false);
  const { name, text, output, result, reason } = entry;
  const long = text.part !== text.all || output !== null && output.part !== output.all;
  const mono = (entry.kind === "command" || entry.kind === "submission") && !entry.hidden;
  return <li className={`run-${entry.kind}`}>
    {result ? <StatusIcon tone={result.tone} /> : null}
    <div>
      <p className={mono ? "mono" : entry.hidden ? "quiet" : undefined}>{name ? <strong>{name}</strong> : null}{name && text.all ? " " : null}{open ? text.all : text.part}</p>
      {entry.kind === "submission" ? <p className="quiet">{result!.label}{reason ? `: ${reason}` : ""}</p> : null}
      {output ? <pre>{open ? output.all : output.part}</pre> : null}
      {entry.outputHidden ? <p className="quiet">{entry.kind === "tool" ? "Input" : "Output"} hidden, it may hold a secret</p> : null}
      {long ? <button type="button" className="link-button" aria-expanded={open} onClick={() => { onUnfold(); setOpen(!open); }}>{open ? "Show less" : "Show all"}</button> : null}
    </div>
    {result ? <p className="run-took">{entry.kind !== "submission" && result.label ? <span className={result.tone === "blocked" ? "run-failed" : undefined}>{result.label}</span> : null}
      {entry.goesOn ? <Elapsed since={entry.sinceEpochMs} /> : entry.finishedAtEpochMs === null ? null : <time>{formatDuration(entry.sinceEpochMs, entry.finishedAtEpochMs)}</time>}</p> : null}
  </li>;
}

/** Counts by itself; the server is not asked for it. */
function Elapsed({ since }: { since: number }) {
  return <time className="run-took">{formatDuration(since, useNow(1_000))}</time>;
}
