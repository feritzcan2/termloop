import type { ChangeLine } from "../model/change-lines.js";
import { StatusIcon } from "./icons.js";

/** One change's state on every line, small enough for a list: a sign and the
    line's name, or with `words` the state itself. */
export function LineStates(props: { lines: readonly ChangeLine[]; words?: boolean }) {
  return <span className={`line-states calm${props.words ? " with-words" : ""}`}>
    {props.lines.map(({ line, tone, word, short, needs }) => <span key={line.key} className={`line-state${needs ? " asks" : ""}`} title={`${line.name}: ${word}`}>
      <StatusIcon tone={tone} /><span className="line-state-name">{line.short}</span>
      {props.words ? <span className="line-state-word"><span className="visually-hidden">: </span>{short}</span> : <span className="visually-hidden">: {word}. </span>}
    </span>)}
  </span>;
}
