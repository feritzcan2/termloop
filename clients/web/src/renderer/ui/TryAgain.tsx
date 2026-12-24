import { useState } from "react";
import type { ChangeView } from "../model/change-model.js";
import type { NextActor } from "../model/next-actor.js";
import { NextActorCell } from "./parts.js";

/** Has a step asked now about one change. Both resolve to what went wrong,
    or null. Absent for someone who may not. */
export type CheckAgain = (at: Readonly<{ projectId: string; taskId: string; milestoneId: string }>) => Promise<string | null>;
export type ActAgain = (actionRunId: string) => Promise<string | null>;

function useTry(act: () => Promise<string | null>) {
  const [state, setState] = useState<Readonly<{ busy: boolean; problem: string | null }>>({ busy: false, problem: null });
  const start = () => {
    setState({ busy: true, problem: null });
    void act().then((problem) => setState({ busy: false, problem }));
  };
  return { ...state, start };
}

/** `warning` stands beside it where trying again may do something twice. */
export function TryAgain(props: { act: () => Promise<string | null>; warning?: string | undefined }) {
  const { busy, problem, start } = useTry(props.act);
  return <div className="act-again">
    <button type="button" className="button small" disabled={busy} onClick={start}>Try again</button>
    {props.warning ? <span className="field-hint">{props.warning}</span> : null}
    {problem ? <p className="access-error" role="alert">{problem}</p> : null}
  </div>;
}

/** What a change in a list waits for, when that is a technical error. */
export function ErrorCell(props: { change: ChangeView; milestoneId: string; actor: NextActor; onCheckAgain: CheckAgain }) {
  const { change, milestoneId, actor } = props;
  const { busy, problem, start } = useTry(() => props.onCheckAgain({ projectId: change.projectId, taskId: change.taskId, milestoneId }));
  return <NextActorCell actor={problem ? { ...actor, label: problem } : actor}>
    <button type="button" className="button small" disabled={busy} aria-label={`Try again: ${change.title}`} onClick={start}>Try again</button>
  </NextActorCell>;
}
