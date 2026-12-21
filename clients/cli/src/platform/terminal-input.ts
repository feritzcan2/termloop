/// Terminal input for secrets the admin types or pipes in, such as a sign-in
/// code. A secret is never echoed, never read from argv, and never kept after
/// it is returned.

/// Raised when the admin presses Ctrl+C at the hidden prompt, where raw mode
/// turns Ctrl+C into a byte instead of SIGINT.
export class InterruptedInput extends Error {
  constructor() {
    super("interrupted");
    this.name = "InterruptedInput";
  }
}

const PIPED_SECRET_MAX_BYTES = 4096;

export function stdinIsTty(): boolean {
  return process.stdin.isTTY === true;
}

/// Writes `prompt` to the terminal (stderr) and reads one line from the
/// terminal on stdin with echo off. Backspace and Ctrl+U edit, Enter ends,
/// Ctrl+C rejects with `InterruptedInput`, Ctrl+D on an empty line ends with
/// nothing.
export function readHiddenLine(prompt: string, signal: AbortSignal): Promise<string> {
  const input = process.stdin;
  if (!input.isTTY) return Promise.reject(new Error("stdin is not a terminal"));
  process.stderr.write(prompt);
  return new Promise((resolve, reject) => {
    let value = "";
    const wasRaw = input.isRaw;
    const finish = (error?: Error) => {
      input.off("data", onData);
      signal.removeEventListener("abort", onAbort);
      input.setRawMode(wasRaw);
      input.pause();
      process.stderr.write("\n");
      const line = value;
      value = "";
      if (error) reject(error);
      else resolve(line);
    };
    const onAbort = () => finish(signal.reason instanceof Error ? signal.reason : new InterruptedInput());
    const onData = (chunk: Buffer | string) => {
      for (const character of String(chunk)) {
        if (character === "\r" || character === "\n") return finish();
        if (character === "\u0003") return finish(new InterruptedInput());
        if (character === "\u0004") {
          if (value === "") return finish();
          continue;
        }
        if (character === "\u007f" || character === "\b") {
          value = [...value].slice(0, -1).join("");
          continue;
        }
        if (character === "\u0015") {
          value = "";
          continue;
        }
        value += character;
      }
    };
    if (signal.aborted) {
      process.stderr.write("\n");
      reject(signal.reason instanceof Error ? signal.reason : new InterruptedInput());
      return;
    }
    signal.addEventListener("abort", onAbort, { once: true });
    input.setRawMode(true);
    input.setEncoding("utf8");
    input.on("data", onData);
    input.resume();
  });
}

/// Reads the first line of piped stdin (at most 4 KiB).
export function readPipedLine(signal: AbortSignal): Promise<string> {
  const input = process.stdin;
  return new Promise((resolve, reject) => {
    let buffered = "";
    const finish = (error?: Error) => {
      input.off("data", onData);
      input.off("end", onEnd);
      input.off("error", onError);
      signal.removeEventListener("abort", onAbort);
      input.pause();
      const line = buffered.split(/\r?\n/, 1)[0] ?? "";
      buffered = "";
      if (error) reject(error);
      else resolve(line);
    };
    const onData = (chunk: Buffer | string) => {
      buffered += String(chunk);
      if (buffered.includes("\n")) return finish();
      if (Buffer.byteLength(buffered) > PIPED_SECRET_MAX_BYTES) {
        buffered = "";
        finish(new Error("the piped code is longer than 4096 bytes"));
      }
    };
    const onEnd = () => finish();
    const onError = () => finish(new Error("could not read the code from stdin"));
    const onAbort = () => finish(signal.reason instanceof Error ? signal.reason : new InterruptedInput());
    if (signal.aborted) return onAbort();
    signal.addEventListener("abort", onAbort, { once: true });
    input.setEncoding("utf8");
    input.on("data", onData);
    input.once("end", onEnd);
    input.once("error", onError);
    input.resume();
  });
}

/// An abort signal raised by Ctrl+C (SIGINT) until `dispose` is called. While
/// it is installed, Ctrl+C no longer ends the process; the caller cleans up.
export function interruptSignal(): { signal: AbortSignal; dispose: () => void } {
  const controller = new AbortController();
  const onInterrupt = () => controller.abort(new InterruptedInput());
  process.on("SIGINT", onInterrupt);
  return { signal: controller.signal, dispose: () => process.off("SIGINT", onInterrupt) };
}

export function writeProgress(line: string): void {
  process.stderr.write(`${line}\n`);
}

/// Resolves after `ms`, or rejects with the signal's reason once it aborts.
export function sleep(ms: number, signal: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    if (signal.aborted) return reject(signal.reason);
    const onAbort = () => {
      clearTimeout(timer);
      reject(signal.reason);
    };
    const timer = setTimeout(() => {
      signal.removeEventListener("abort", onAbort);
      resolve();
    }, ms);
    signal.addEventListener("abort", onAbort, { once: true });
  });
}
