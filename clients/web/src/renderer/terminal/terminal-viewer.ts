import {
  INITIAL_VIEWER_STATE,
  type ScreenDocument,
  type ScreenElement,
  type TerminalViewerHandle,
  type TerminalViewerPort,
  type ViewerState,
  type WatchTarget,
} from "../terminal-watch.js";
import type { TerminalWatchSource, WatchEvent } from "../transport/terminal-source.js";
import { DomScreen } from "./dom-screen.js";
import { WatchEmulator } from "./xterm/watch-emulator.js";

export type ViewerOptions = Readonly<{
  source: TerminalWatchSource;
  target: WatchTarget;
  document: ScreenDocument;
  /** Where rows are drawn. */
  screen: ScreenElement;
  onState: (state: ViewerState) => void;
  /** Schedules a repaint; `requestAnimationFrame` in a browser. */
  schedule?: (callback: () => void) => void;
}>;

/** Connects one watch to one emulator and one screen. It reads and draws;
    it has no way to write to the session. Scrolling and sizing are local:
    the emulator takes the PTY's grid from the daemon, and the page scales
    or scrolls that grid to fit. */
export class TerminalViewer implements TerminalViewerHandle {
  readonly #emulator = new WatchEmulator();
  readonly #screen: DomScreen;
  #state: ViewerState = INITIAL_VIEWER_STATE;
  #stop: (() => void) | null = null;
  #scheduled = false;
  #disposed = false;

  constructor(private readonly options: ViewerOptions) {
    this.#screen = new DomScreen(options.document, options.screen);
  }

  /** Reply characters that reached the emulator's data events, all dropped. */
  get discardedReplyBytes(): number { return this.#emulator.discardedReplyBytes; }

  get state(): ViewerState { return this.#state; }

  start(): void {
    if (this.#stop || this.#disposed) return;
    this.#paint();
    this.#stop = this.options.source.watch(this.options.target, (event) => this.#handle(event));
  }

  stop(): void {
    this.#disposed = true;
    this.#stop?.();
    this.#stop = null;
    this.#emulator.dispose();
  }

  scroll(lines: number): void {
    this.#emulator.scrollLines(lines);
    this.#requestPaint();
  }

  scrollToBottom(): void {
    this.#emulator.scrollToBottom();
    this.#requestPaint();
  }

  /** The emulator's text, for tests. */
  text(): string { return this.#emulator.text(); }

  #handle(event: WatchEvent): void {
    if (this.#disposed) return;
    switch (event.kind) {
      case "status": this.#update({ status: event.status }); break;
      case "reset":
        this.#emulator.reset();
        this.#update({ gaps: 0 });
        this.#requestPaint();
        break;
      case "grid":
        this.#emulator.resize(event.rows, event.cols);
        this.#update({ grid: { rows: event.rows, cols: event.cols } });
        this.#requestPaint();
        break;
      case "output": this.#emulator.write(event.bytes, () => this.#requestPaint()); break;
      case "gap": this.#update({ gaps: this.#state.gaps + 1 }); break;
    }
  }

  #update(patch: Partial<ViewerState>): void {
    this.#state = { ...this.#state, ...patch };
    this.options.onState(this.#state);
  }

  #requestPaint(): void {
    if (this.#scheduled || this.#disposed) return;
    this.#scheduled = true;
    (this.options.schedule ?? ((callback) => setTimeout(callback, 0)))(() => {
      this.#scheduled = false;
      if (!this.#disposed) this.#paint();
    });
  }

  #paint(): void {
    const screen = this.#emulator.screen();
    this.#screen.render(screen);
    if (screen.scrolledBack !== this.#state.scrolledBack) this.#update({ scrolledBack: screen.scrolledBack });
  }
}

/** The viewer port over one terminal source: each `open` starts a viewer
    and stops the one before, so one terminal is live at a time. */
export function createTerminalViewers(source: TerminalWatchSource): TerminalViewerPort {
  let current: TerminalViewer | null = null;
  return {
    open(options) {
      current?.stop();
      const viewer = new TerminalViewer({ source, ...options });
      current = viewer;
      viewer.start();
      return viewer;
    },
  };
}
