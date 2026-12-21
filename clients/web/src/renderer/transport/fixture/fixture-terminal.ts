import type { TerminalWatchSource, WatchEvent, WatchListener, WatchTarget } from "../terminal-source.js";

const ESC = "\u001b";
const BEL = "\u0007";

/** A canned terminal recording for the fixture build. It includes the
    hostile sequences the viewer must neutralise (an OSC 8 link, an OSC 52
    clipboard write, a title change, a device-attributes query, a bell) next
    to ordinary coloured output, so the fixture shows what the daemon build
    shows. */
export const FIXTURE_RECORDING: readonly string[] = [
  `${ESC}]0;fixture title must not appear${BEL}`,
  `${ESC}[1;32m$${ESC}[0m pnpm test --filter payments-api\r\n`,
  `\r\n ${ESC}[32m✓${ESC}[0m refunds/idempotency.test.ts ${ESC}[2m(14 tests)${ESC}[0m\r\n`,
  ` ${ESC}[32m✓${ESC}[0m refunds/retry.test.ts ${ESC}[2m(9 tests)${ESC}[0m\r\n`,
  ` ${ESC}[33m!${ESC}[0m webhooks/jitter.test.ts ${ESC}[2m(1 skipped)${ESC}[0m\r\n`,
  `\r\n ${ESC}[1mTest Files${ESC}[0m  ${ESC}[1;32m3 passed${ESC}[0m (3)\r\n`,
  `      ${ESC}[1mTests${ESC}[0m  ${ESC}[1;32m23 passed${ESC}[0m | ${ESC}[33m1 skipped${ESC}[0m (24)\r\n\r\n`,
  `Docs: ${ESC}]8;;https://example.invalid/should-not-be-a-link${ESC}\\plain link text${ESC}]8;;${ESC}\\\r\n`,
  `${ESC}]52;c;ZXhmaWx0cmF0ZWQ=${BEL}${ESC}[c${BEL}`,
  `${ESC}[38;2;143;184;255mReviewing the diff against the PR review step…${ESC}[0m\r\n`,
  `${ESC}[7m inverse ${ESC}[0m ${ESC}[4munderlined${ESC}[0m ${ESC}[9mstruck${ESC}[0m ${ESC}[3mitalic${ESC}[0m\r\n`,
];

const encoder = new TextEncoder();

/** Plays the recording once per watch, then stays live and quiet. */
export function createFixtureTerminalSource(options: Readonly<{
  setTimer?: (callback: () => void, delayMs: number) => unknown;
  clearTimer?: (handle: unknown) => void;
  chunkDelayMs?: number;
}> = {}): TerminalWatchSource {
  const setTimer = options.setTimer ?? ((callback: () => void, delayMs: number) => setTimeout(callback, delayMs));
  const clearTimer = options.clearTimer ?? ((handle: unknown) => clearTimeout(handle as ReturnType<typeof setTimeout>));
  const chunkDelayMs = options.chunkDelayMs ?? 120;
  let stopCurrent: (() => void) | null = null;
  return {
    watch(_target: WatchTarget, listener: WatchListener) {
      stopCurrent?.();
      let active = true;
      let timer: unknown = null;
      const emit = (event: WatchEvent) => { if (active) listener(event); };
      const steps: (() => void)[] = [
        () => emit({ kind: "status", status: { kind: "connecting" } }),
        () => { emit({ kind: "reset" }); emit({ kind: "grid", rows: 14, cols: 96 }); emit({ kind: "status", status: { kind: "live" } }); },
        ...FIXTURE_RECORDING.map((chunk) => () => emit({ kind: "output", bytes: encoder.encode(chunk) })),
      ];
      let index = 0;
      const next = () => {
        timer = null;
        if (!active || index >= steps.length) return;
        steps[index++]!();
        timer = setTimer(next, chunkDelayMs);
      };
      timer = setTimer(next, 0);
      const stop = () => {
        active = false;
        if (timer !== null) clearTimer(timer);
        timer = null;
        if (stopCurrent === stop) stopCurrent = null;
      };
      stopCurrent = stop;
      return stop;
    },
  };
}
