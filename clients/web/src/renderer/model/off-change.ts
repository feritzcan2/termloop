import { MERGED_WITHOUT_YES, type ChangeLine } from "./change-lines.js";
import type { ChangeView } from "./change-model.js";

/** What a change reads whose developer is off in its Project. */
export const OFF_WORDS = "Off for this developer";

/** Where it would wait or ask a person; what happened stays as it is. */
function offLine(line: ChangeLine): ChangeLine {
  const stands = (line.state === "at" || line.state === "stopped") && line.tone !== "evaluating" && line.word !== MERGED_WITHOUT_YES;
  return stands || line.needs ? { ...line, tone: "off", word: OFF_WORDS, short: "Off", needs: false } : line;
}

/** The same change while its developer is off: it stands where it stood, and
    nothing about it waits for anyone or can be decided. */
export function offChange(change: ChangeView): ChangeView {
  return {
    ...change,
    off: true,
    verdict: "off",
    attention: null,
    stop: null,
    decisionBasis: null,
    standings: change.standings.map((standing) => ({ ...standing, attention: null, fixing: false })),
    lines: change.lines.map(offLine),
    steps: change.steps.map((step) => ({
      ...step,
      ...(step.isCurrent ? { waitingOn: null, nextAttemptAtEpochMs: null } : {}),
      fixer: step.fixer && { ...step.fixer, waiting: null },
    })),
  };
}
