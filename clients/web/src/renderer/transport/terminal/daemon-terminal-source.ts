import { AccessFailure } from "../../access/access-connection.js";
import type { TerminalWatchSource, WatchEvent, WatchListener, WatchStatus, WatchTarget } from "../terminal-source.js";
import type { TerminalWatch, WatchFrameEvent } from "./watch-connection.js";

/** Whether the page is in the foreground, and when that changes. */
export type PageVisibility = Readonly<{
  hidden(): boolean;
  onChange(listener: () => void): () => void;
}>;

export type DaemonTerminalSourceOptions = Readonly<{
  /** Opens one signed-in `/terminal` socket attached to the target. */
  open: (target: WatchTarget, onFrame: (event: WatchFrameEvent) => void) => Promise<TerminalWatch>;
  /** A failure a person must resolve (revoked key, changed identity). */
  onAccessProblem?: (failure: AccessFailure) => void;
  visibility?: PageVisibility;
  setTimer?: (callback: () => void, delayMs: number) => unknown;
  clearTimer?: (handle: unknown) => void;
  random?: () => number;
  initialBackoffMs?: number;
  maxBackoffMs?: number;
  /** How long a hidden page keeps its socket before detaching. */
  backgroundGraceMs?: number;
}>;

/** The page's visibility in a browser; always visible elsewhere. */
export function documentVisibility(): PageVisibility {
  if (typeof document === "undefined") return { hidden: () => false, onChange: () => () => undefined };
  return {
    hidden: () => document.visibilityState === "hidden",
    onChange(listener) {
      document.addEventListener("visibilitychange", listener);
      return () => document.removeEventListener("visibilitychange", listener);
    },
  };
}

/** A Session's error frame that means it is not (or no longer) there. */
function sessionGone(message: string): boolean {
  return /not found|epoch|exited|closed|no such/i.test(message);
}

/** An error frame that means this device may not do what it asked. The
    daemon lets every paired device watch today; this keeps a future
    per-capability refusal from looping as a reconnect. */
function capabilityDenied(message: string): boolean {
  return /not allow|denied|permission|forbidden/i.test(message);
}

type Resolved = Required<Omit<DaemonTerminalSourceOptions, "onAccessProblem">> & Readonly<{ onAccessProblem: DaemonTerminalSourceOptions["onAccessProblem"] }>;

class Watcher {
  #active = true;
  #watch: TerminalWatch | null = null;
  #attempt = 0;
  #retryTimer: unknown = null;
  #hiddenTimer: unknown = null;
  #paused = false;
  #generation = 0;
  readonly #stopVisibility: () => void;

  constructor(private readonly options: Resolved, private readonly target: WatchTarget, private readonly listener: WatchListener) {
    this.#stopVisibility = options.visibility.onChange(() => this.#visibilityChanged());
    this.#later(0, () => {
      if (options.visibility.hidden()) this.#pause();
      else this.#connect();
    });
  }

  stop(): void {
    if (!this.#active) return;
    this.#active = false;
    this.#stopVisibility();
    this.#clear();
    this.#close();
  }

  #emit(event: WatchEvent): void { if (this.#active) this.listener(event); }
  #status(status: WatchStatus): void { this.#emit({ kind: "status", status }); }

  #later(delayMs: number, run: () => void): unknown {
    return this.options.setTimer(() => { if (this.#active) run(); }, delayMs);
  }

  #clear(): void {
    for (const timer of [this.#retryTimer, this.#hiddenTimer]) if (timer !== null) this.options.clearTimer(timer);
    this.#retryTimer = null;
    this.#hiddenTimer = null;
  }

  #close(): void {
    this.#generation += 1;
    const watch = this.#watch;
    this.#watch = null;
    watch?.close();
  }

  #finish(status: WatchStatus): void {
    this.#status(status);
    this.#active = false;
    this.#stopVisibility();
    this.#clear();
    this.#close();
  }

  #connect(): void {
    this.#retryTimer = null;
    const generation = ++this.#generation;
    this.#status({ kind: "connecting" });
    let attached = false;
    const onFrame = (event: WatchFrameEvent) => {
      if (generation !== this.#generation || !this.#active) return;
      switch (event.kind) {
        case "attached":
          attached = true;
          this.#attempt = 0;
          this.#emit({ kind: "reset" });
          this.#status({ kind: "live" });
          break;
        case "grid": this.#emit({ kind: "grid", rows: event.rows, cols: event.cols }); break;
        case "output": this.#emit({ kind: "output", bytes: event.bytes }); break;
        case "gap": this.#emit({ kind: "gap" }); break;
        case "ended": this.#finish({ kind: "ended" }); break;
        case "refused":
          if (capabilityDenied(event.message)) this.#finish({ kind: "denied" });
          else if (!attached || sessionGone(event.message)) this.#finish({ kind: "notFound" });
          break;
      }
    };
    this.options.open(this.target, onFrame).then((watch) => {
      if (!this.#active || generation !== this.#generation) { watch.close(); return; }
      this.#watch = watch;
      watch.onClose(() => {
        if (this.#watch === watch) this.#lost();
      });
    }, (error: unknown) => {
      if (!this.#active || generation !== this.#generation) return;
      if (error instanceof AccessFailure && !error.retryable) {
        this.options.onAccessProblem?.(error);
        this.#finish(error.kind === "credentialRejected" ? { kind: "revoked" } : { kind: "failed", message: error.message });
        return;
      }
      this.#lost();
    });
  }

  #lost(): void {
    this.#close();
    if (this.#paused) return;
    const { initialBackoffMs, maxBackoffMs, random } = this.options;
    const ceiling = Math.min(maxBackoffMs, initialBackoffMs * 2 ** Math.min(this.#attempt, 16));
    this.#attempt += 1;
    const delayMs = Math.round(ceiling / 2 + random() * (ceiling / 2));
    this.#status({ kind: "reconnecting", delayMs });
    this.#retryTimer = this.#later(delayMs, () => this.#connect());
  }

  #pause(): void {
    this.#hiddenTimer = null;
    this.#paused = true;
    if (this.#retryTimer !== null) { this.options.clearTimer(this.#retryTimer); this.#retryTimer = null; }
    this.#close();
    this.#status({ kind: "paused" });
  }

  #visibilityChanged(): void {
    if (!this.#active) return;
    if (this.options.visibility.hidden()) {
      if (!this.#paused && this.#hiddenTimer === null) this.#hiddenTimer = this.#later(this.options.backgroundGraceMs, () => this.#pause());
      return;
    }
    if (this.#hiddenTimer !== null) { this.options.clearTimer(this.#hiddenTimer); this.#hiddenTimer = null; }
    if (this.#paused) {
      this.#paused = false;
      this.#attempt = 0;
      this.#connect();
    }
  }
}

/** Watches terminals over the daemon's `/terminal` plane.

    - One live watch at a time: a new `watch` stops the previous one.
    - Every (re)attach starts with `reset`, then the daemon's grid and its
      bounded replay, then live output.
    - A dropped socket reconnects with jittered exponential backoff (1 s up
      to 30 s); a revoked key, a refused device, a changed server identity, a
      version mismatch, an ended or missing session stop for good.
    - A page left in the background closes its socket after
      `backgroundGraceMs` (10 s) and reattaches when it is shown again. */
export function createDaemonTerminalSource(options: DaemonTerminalSourceOptions): TerminalWatchSource {
  const resolved: Resolved = {
    open: options.open,
    onAccessProblem: options.onAccessProblem,
    visibility: options.visibility ?? documentVisibility(),
    setTimer: options.setTimer ?? ((callback: () => void, delayMs: number) => setTimeout(callback, delayMs)),
    clearTimer: options.clearTimer ?? ((handle: unknown) => clearTimeout(handle as ReturnType<typeof setTimeout>)),
    random: options.random ?? Math.random,
    initialBackoffMs: options.initialBackoffMs ?? 1_000,
    maxBackoffMs: options.maxBackoffMs ?? 30_000,
    backgroundGraceMs: options.backgroundGraceMs ?? 10_000,
  };
  let current: Watcher | null = null;
  return {
    watch(target, listener) {
      current?.stop();
      const watcher = new Watcher(resolved, target, listener);
      current = watcher;
      return () => {
        watcher.stop();
        if (current === watcher) current = null;
      };
    },
  };
}
