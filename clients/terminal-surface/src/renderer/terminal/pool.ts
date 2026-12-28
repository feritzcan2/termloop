import type { TerminalPresentation, TerminalPresentationPort } from "./presentation.js";
import { TerminalWriteBatcher } from "./output-batcher.js";
import { TerminalOutputTail, continueReplay } from "./replay-continuity.js";
import { hasVisibleOutput } from "./visible-output.js";
import { TerminalReplayBuffer, type TerminalGrid } from "./replay-buffer.js";
import {
  KIND_ACK,
  KIND_EOF,
  KIND_ERROR,
  KIND_GAP,
  KIND_OUTPUT,
  KIND_REPLAY_OUTPUT,
  KIND_RESIZE,
  decodeGrid,
  replayMouseModesSequence,
} from "@termloop/terminal-wire";
import type { AttachmentEvent } from "./attachment.js";
import type { TerminalBufferProbe, TerminalSurface, TerminalSurfaceFactory } from "./surface.js";
import type { AppearanceTheme } from "./surface.js";

export type TerminalSession = { id: string; runtime_epoch: number; lifecycle_state: string };
export type TerminalRetentionPolicy<S> = {
  retain(session: S): boolean;
  canAttach(session: S): boolean;
  connectionScope(session: S): string;
};

export type TerminalAttachmentLike = {
  onEvent(listener: (event: AttachmentEvent) => void): () => void;
  input(data: string | Uint8Array): boolean;
  resize(rows: number, cols: number): void;
  focus(): void;
  acknowledge(bytes: number, startupReplay: boolean): void;
  dispose(): void;
};
export type AttachmentFactory<S> = (session: S) => Promise<TerminalAttachmentLike>;
type Entry<S> = {
  session: S;
  presentation: TerminalPresentation;
  tail: TerminalOutputTail;
  batcher?: TerminalWriteBatcher;
  replay?: TerminalReplayBuffer;
  removeErrorListener?: (() => void) | undefined;
  readRevision: number;
  rendererFailed: boolean;
  surface: TerminalSurface | undefined;
  surfaceReady: boolean;
  attachment: TerminalAttachmentLike | undefined;
  attaching: Promise<void> | undefined;
  dimensions: { rows: number; cols: number } | undefined;
  mounted: boolean;
  covered: boolean;
  mountToken: object | undefined;
  resizeOwner: boolean | undefined;
  /** The PTY grid the daemon last reported, in order with the output written so far. */
  grid: TerminalGrid | undefined;
  /** The grid the surface was last told to pin, undefined while it fits its pane. */
  pinnedGrid: TerminalGrid | undefined;
  measurement: { started: number; resolve(value: number): void; reject(error: Error): void; timeout: ReturnType<typeof setTimeout> } | undefined;
};

const decoder = new TextDecoder();
const BRACKETED_PASTE_START = "\x1b[200~";

/// Whether input came from the user typing or pasting. Replies to program queries,
/// focus reports and mouse reports are input too and all open with ESC; counting
/// them would let two clients that answer the same query keep taking the size from
/// each other.
function isTypedInput(data: string | Uint8Array): boolean {
  const start = typeof data === "string" ? data : decoder.decode(data.subarray(0, BRACKETED_PASTE_START.length));
  return start !== "" && (!start.startsWith("\x1b") || start.startsWith(BRACKETED_PASTE_START));
}

/// The daemon refuses an attach whose Session is no longer running. When that
/// happens moments after a launch, the process simply exited first.
export function sessionStoppedDuringAttach(error: unknown): boolean {
  return String(error).includes("sessionNotRunning");
}

export class TerminalPool<S extends TerminalSession> {
  readonly #entries = new Map<string, Entry<S>>();
  readonly #presentationListeners = new Set<() => void>();
  readonly presentationPort: TerminalPresentationPort = {
    subscribe: (listener) => { this.#presentationListeners.add(listener); return () => this.#presentationListeners.delete(listener); },
    snapshot: (id) => this.#entries.get(id)?.presentation,
    read: (id, enabled) => { void this.#read(id, enabled); },
    recover: (id) => { void this.#recover(id); },
    cover: (id, covered) => {
      const entry = this.#entries.get(id);
      if (!entry) return;
      entry.covered = covered;
      if (entry.mounted) entry.surface?.setVisible?.(this.#visible && !covered && entry.presentation.reading === undefined);
    },
  };

  #present(entry: Entry<S>, patch: Partial<TerminalPresentation>): void {
    if (entry.rendererFailed) patch = { ...patch, phase: "failed", notice: "Terminal display stopped. Reopen the view to recover." };
    if (Object.entries(patch).every(([key, value]) => entry.presentation[key as keyof TerminalPresentation] === value)) return;
    entry.presentation = { ...entry.presentation, ...patch };
    for (const listener of this.#presentationListeners) listener();
  }

  async #read(id: string, enabled: boolean): Promise<void> {
    const entry = this.#entries.get(id);
    if (!entry?.surface) return;
    const revision = ++entry.readRevision;
    if (!enabled) {
      this.#present(entry, { reading: undefined, unread: false });
      entry.surface.setVisible?.(this.#visible && !entry.covered && entry.presentation.reading === undefined);
      entry.surface.scrollToBottom?.();
      return;
    }
    entry.batcher?.flush();
    try {
      const text = await entry.surface.readText?.() ?? entry.surface.probe()?.text;
      if (text === undefined) throw new Error("terminal snapshot unavailable");
      if (revision !== entry.readRevision || !entry.mounted) return;
      this.#present(entry, { reading: text, unread: false });
      entry.surface.setVisible?.(false);
    } catch { this.#present(entry, { notice: "The reading view could not be captured." }); }
  }

  async #recover(id: string): Promise<void> {
    const entry = this.#entries.get(id);
    const container = entry?.surface?.container?.();
    if (!entry || !container) return;
    this.#disposeRuntime(entry);
    entry.tail.clear();
    this.#present(entry, { phase: "connecting", reading: undefined, notice: undefined });
    try { await this.mount(id, container); }
    catch { this.#present(entry, { phase: "failed", notice: "The terminal view could not be reopened." }); }
  }

  readonly #resizeOwnershipListeners = new Set<() => void>();
  #resizeOwnershipRevision = 0;
  #focusedSessionId: string | undefined;
  #visible = true;
  #windowActive = false;
  #appearanceTheme: AppearanceTheme = "dark";

  constructor(
    private readonly surfaceFactory: TerminalSurfaceFactory,
    private readonly attachmentFactory: AttachmentFactory<S>,
    private readonly diagnosticsEnabled = false,
    private readonly onImagePaste: (sessionId: string) => void,
    private readonly policy: TerminalRetentionPolicy<S>,
    private readonly onFileDrop: (sessionId: string, paths: string[]) => void = () => {},
  ) {}

  reconcile(sessions: readonly S[]): void {
    const retained = new Map(sessions
      .filter(this.policy.retain)
      .map((session) => [session.id, session]));
    for (const [id, entry] of this.#entries) {
      const next = retained.get(id);
      if (!next) {
        if (this.#focusedSessionId === id) this.#focusedSessionId = undefined;
        this.#disposeEntry(entry);
        this.#entries.delete(id);
      } else {
        const lifecycleChanged = next.lifecycle_state !== entry.session.lifecycle_state;
        const runtimeChanged = next.runtime_epoch !== entry.session.runtime_epoch;
        entry.session = next;
        if (runtimeChanged || (lifecycleChanged && next.lifecycle_state !== "running")) {
          // A process lifecycle change may retire an attachment, but the
          // user-owned terminal surface and its scrollback remain until the
          // Session descriptor itself is explicitly closed.
          this.#detachAttachment(entry);
        }
        if (runtimeChanged) { entry.tail.clear(); this.#present(entry, { phase: "connecting", blank: true, notice: undefined, input: undefined, reading: undefined }); }
        if (runtimeChanged && entry.mounted) {
          entry.surfaceReady = false;
          entry.mountToken = undefined;
          entry.surface?.unmount();
          entry.mounted = false;
        } else if (this.policy.canAttach(next) && entry.mounted) {
          void this.#ensureAttachment(entry);
        }
        if (!this.policy.canAttach(next)) this.#present(entry, { phase: "exited", progress: undefined });
        if (lifecycleChanged && entry.mounted) {
          entry.surface?.setVisible?.(this.#visible && !entry.covered && entry.presentation.reading === undefined);
        }
      }
    }
    for (const session of retained.values()) {
      if (!this.#entries.has(session.id)) {
        this.#entries.set(session.id, {
          session,
          presentation: { phase: this.policy.canAttach(session) ? "connecting" : "exited", blank: true },
          tail: new TerminalOutputTail(),
          readRevision: 0,
          rendererFailed: false,
          surface: undefined,
          surfaceReady: false,
          attachment: undefined,
          attaching: undefined,
          dimensions: undefined,
          mounted: false,
          covered: false,
          mountToken: undefined,
          resizeOwner: undefined,
          grid: undefined,
          pinnedGrid: undefined,
          measurement: undefined,
        });
      }
    }
  }

  async mount(sessionId: string, container: HTMLElement): Promise<void> {
    const entry = this.#entries.get(sessionId);
    if (!entry) throw new Error("session is not in terminal pool");
    if (!entry.surface) {
      entry.surface = this.surfaceFactory(
        (data) => {
          // A native surface keeps clicks and keys away from the DOM, so in a window
          // that was already active only the typed bytes show that the user is here.
          if (isTypedInput(data)) this.#claimSize(entry);
          entry.attachment?.input(data);
        },
        (rows, cols) => {
          entry.dimensions = { rows, cols };
          entry.attachment?.resize(rows, cols);
        },
        () => this.onImagePaste(entry.session.id),
        (paths) => this.onFileDrop(entry.session.id, paths),
      );
      entry.surface.setAppearanceTheme?.(this.#appearanceTheme);
      const surface = entry.surface;
      entry.batcher = new TerminalWriteBatcher((bytes, done) => surface.write(bytes, done));
      entry.removeErrorListener = surface.onError?.(() => { entry.rendererFailed = true; this.#present(entry, { phase: "failed" }); });
      entry.replay = new TerminalReplayBuffer((bytes, complete, mouseModes, grids) => {
        const previous = entry.tail.snapshot();
        const continuation = continueReplay(previous, bytes);
        const skipped = bytes.length - continuation.bytes.length;
        if (!complete) this.#present(entry, { notice: "Recent output is incomplete. Waiting for live output." });
        if (previous.length && !bytes.length) this.#present(entry, { notice: "Connection restored. Output produced while disconnected may be unavailable." });
        if (!continuation.continuous && bytes.length) {
          entry.tail.clear();
          // RIS clears scrollback. Preserve the existing normal screen by
          // scrolling it into history, then replay onto a clean active screen.
          const rows = Math.max(1, Math.min(1024, entry.dimensions?.rows ?? 24));
          surface.write(new TextEncoder().encode("\x1b[?1049l\x1b[?1047l\x1b[?47l\x1b[!p\x1b[0m\x1b[r\x1b[9999;1H"
            + "\r\n".repeat(rows) + "\x1b[H"), () => {});
          this.#present(entry, { notice: "Connection restored with a gap. Previously displayed output is still above." });
        }
        const attachment = entry.attachment;
        const ready = () => {
          if (entry.surface === surface && entry.attachment === attachment
            && ["connecting", "replaying", "live"].includes(entry.presentation.phase)) {
            this.#present(entry, { phase: "live", progress: undefined });
          }
        };
        // Grid changes take effect between the bytes around them; those within the
        // overlap already on screen collapse to the newest one before the rest.
        let written = 0;
        for (const { offset, grid } of grids) {
          const at = Math.max(0, offset - skipped);
          if (at > written) this.#write(entry, continuation.bytes.subarray(written, at), () => {});
          written = Math.max(written, at);
          this.#reportGrid(entry, grid);
        }
        const rest = continuation.bytes.subarray(written);
        if (rest.length) this.#write(entry, rest, mouseModes === undefined ? ready : () => {});
        // Restore the program's wheel protocol even when startup modes fell out of
        // the replay ring. These synthetic bytes must never enter the overlap tail.
        if (mouseModes !== undefined) entry.batcher?.push(replayMouseModesSequence(mouseModes), ready);
        else if (!rest.length) ready();
      }, (progress) => this.#present(entry, { phase: "replaying", progress }));
    }
    const mountToken = {};
    entry.mounted = true;
    entry.mountToken = mountToken;
    entry.surfaceReady = false;
    const surface = entry.surface;
    const mounting = surface.mount(container, true);
    if (mounting) await mounting;
    if (!entry.mounted || entry.mountToken !== mountToken || entry.surface !== surface) return;
    entry.surfaceReady = true;
    entry.surface.setVisible?.(this.#visible && !entry.covered && entry.presentation.reading === undefined);
    if (this.policy.canAttach(entry.session)) {
      await this.#ensureAttachment(entry);
      // The ownership report may still be on its way; claiming a size this client
      // already owns changes nothing.
      if (this.#windowActive && entry.mountToken === mountToken) entry.attachment?.focus();
    }
  }

  unmount(sessionId: string): void {
    if (this.#focusedSessionId === sessionId) this.#focusedSessionId = undefined;
    const entry = this.#entries.get(sessionId);
    if (!entry?.surface || !entry.mounted) return;
    entry.mountToken = undefined;
    entry.readRevision++;
    entry.mounted = false;
    entry.surfaceReady = false;
    entry.surface.unmount();
  }

  focus(sessionId: string): void {
    const entry = this.#entries.get(sessionId);
    if (!entry) return;
    this.#focusedSessionId = sessionId;
    entry?.attachment?.focus();
    if (entry && !entry.covered && entry.presentation.reading === undefined) entry.surface?.focus();
  }

  subscribeResizeOwnership = (listener: () => void): (() => void) => {
    this.#resizeOwnershipListeners.add(listener);
    return () => this.#resizeOwnershipListeners.delete(listener);
  };

  resizeOwnershipRevision = (): number => this.#resizeOwnershipRevision;

  resizeOwnership(sessionId: string): boolean | undefined {
    return this.#entries.get(sessionId)?.resizeOwner;
  }

  /// Tells the pool whether the user is working in this window. A Session has one
  /// PTY size, and a pane narrower than it shows mis-wrapped, overlapping rows, so
  /// the window the user turns to takes the size of every pane it shows.
  setWindowActive(active: boolean): void {
    if (this.#windowActive === active) return;
    this.#windowActive = active;
    if (!active) return;
    const focused = this.#focusedSessionId === undefined ? undefined : this.#entries.get(this.#focusedSessionId);
    for (const entry of this.#entries.values()) {
      if (entry.mounted && entry !== focused) this.#claimSize(entry);
    }
    // The gateway reclaims the last claimed Session first after a reconnect.
    if (focused?.mounted) this.#claimSize(focused);
  }

  #claimSize(entry: Entry<S>): void {
    if (entry.resizeOwner === false) entry.attachment?.focus();
  }

  setVisible(visible: boolean): void {
    if (this.#visible === visible) return;
    this.#visible = visible;
    for (const entry of this.#entries.values()) {
      if (entry.mounted) {
        entry.surface?.setVisible?.(visible && !entry.covered && entry.presentation.reading === undefined);
      }
    }
  }

  setAppearanceTheme(theme: AppearanceTheme): void {
    if (this.#appearanceTheme === theme) return;
    this.#appearanceTheme = theme;
    for (const entry of this.#entries.values()) entry.surface?.setAppearanceTheme?.(theme);
  }

  async submitInput(sessionId: string, data: string): Promise<void> {
    const entry = this.#entries.get(sessionId);
    if (!entry || entry.session.lifecycle_state !== "running") {
      throw new Error("target Session is no longer running");
    }
    if (!entry.surface || !entry.mounted) {
      throw new Error("target Session is not mounted");
    }
    if (!entry.surfaceReady) {
      throw new Error("target Session is still mounting");
    }
    const runtimeEpoch = entry.session.runtime_epoch;
    await this.#ensureAttachment(entry);
    if (entry.session.runtime_epoch !== runtimeEpoch || !entry.attachment) {
      throw new Error("target Session changed before input could be delivered");
    }
    if (!entry.attachment.input(data)) {
      throw new Error("terminal input queue rejected the review notes");
    }
  }

  /// Pastes text into a live, mounted Session through its surface's paste
  /// semantics, unlike submitInput which writes raw bytes.
  async paste(sessionId: string, text: string): Promise<void> {
    const entry = this.#entries.get(sessionId);
    if (!entry || entry.session.lifecycle_state !== "running") {
      throw new Error("target Session is no longer running");
    }
    if (!entry.surface?.paste || !entry.mounted || !entry.surfaceReady) {
      throw new Error("target Session is not ready for paste");
    }
    await entry.surface.paste(text);
  }

  probe(sessionId: string): TerminalBufferProbe | undefined {
    return this.#entries.get(sessionId)?.surface?.probe();
  }

  async diagnosticText(sessionId: string): Promise<string | undefined> {
    if (!this.diagnosticsEnabled) throw new Error("terminal diagnostics are disabled");
    const surface = this.#entries.get(sessionId)?.surface;
    if (!surface) return undefined;
    return surface.diagnosticText ? surface.diagnosticText() : surface.probe()?.text;
  }

  state(sessionId: string): "live" | "warm" | "cold" | undefined {
    const entry = this.#entries.get(sessionId);
    if (!entry) return undefined;
    if (entry.mounted) return "live";
    return entry.surface ? "warm" : "cold";
  }

  async measureEcho(sessionId: string): Promise<number> {
    if (!this.diagnosticsEnabled) throw new Error("terminal diagnostics are disabled");
    const entry = this.#entries.get(sessionId);
    if (!entry?.attachment || !entry.surface || !entry.mounted) throw new Error("terminal is not ready for latency measurement");
    if (entry.measurement) throw new Error("terminal latency measurement is already running");
    const result = new Promise<number>((resolve, reject) => {
      const timeout = setTimeout(() => {
        if (entry.measurement?.timeout === timeout) entry.measurement = undefined;
        reject(new Error("terminal echo measurement timed out"));
      }, 5_000);
      entry.measurement = { started: performance.now(), resolve, reject, timeout };
    });
    entry.attachment.input("x");
    return result;
  }

  clearInputLine(sessionId: string): void {
    if (!this.diagnosticsEnabled) throw new Error("terminal diagnostics are disabled");
    this.#entries.get(sessionId)?.attachment?.input("\u0015");
  }

  dispose(): void {
    this.#focusedSessionId = undefined;
    for (const entry of this.#entries.values()) this.#disposeEntry(entry);
    this.#entries.clear();
  }

  reconnectAttachments(profileId?: string): void {
    for (const entry of this.#entries.values()) {
      if (profileId && this.policy.connectionScope(entry.session) !== profileId) continue;
      this.#detachAttachment(entry);
      if (entry.surface && this.policy.canAttach(entry.session)) {
        void this.#ensureAttachment(entry);
      }
    }
  }

  async #ensureAttachment(entry: Entry<S>): Promise<void> {
    // Reconciliation and reconnect can also enter here while a native mount
    // is still measuring its pane. They must obey the same geometry gate.
    if (!entry.surfaceReady) return;
    if (!this.policy.canAttach(entry.session)) return;
    if (entry.attachment || entry.attaching) return entry.attaching;
    const surface = entry.surface;
    const runtimeEpoch = entry.session.runtime_epoch;
    const pending = this.attachmentFactory(entry.session)
      .then((attachment) => {
        if (
          entry.attaching !== pending
          || entry.surface !== surface
          || entry.session.runtime_epoch !== runtimeEpoch
          || !this.policy.canAttach(entry.session)
        ) {
          attachment.dispose();
          return;
        }
        entry.attachment = attachment;
        // MessagePort preserves send order. Put the real pane grid ahead of
        // onEvent(), which opens output credit and startup replay, so a TUI
        // cannot paint its first frame at the daemon's placeholder PTY size.
        if (entry.dimensions) attachment.resize(entry.dimensions.rows, entry.dimensions.cols);
        // Selection can precede an asynchronous native mount or transport
        // attachment. Only the still-selected, mounted pane may claim size.
        if (entry.mounted && this.#focusedSessionId === entry.session.id) attachment.focus();
        attachment.onEvent((event) => this.#handleEvent(entry, attachment, event));
      })
      .catch((error) => {
        // A process that ends between the attach request and its validation —
        // a run whose command fails at once, a shell the user just exited — is
        // reporting its own outcome, not a broken connection. The Session row
        // already states that it stopped, so a red transport error would only
        // obscure it. Every other failure stays visible.
        if (entry.attaching !== pending) return;
        if (sessionStoppedDuringAttach(error)) {
          this.#present(entry, { phase: "exited", progress: undefined });
          return;
        }
        this.#present(entry, { phase: "failed", notice: `Terminal connection failed: ${String(error)}` });
      })
      .finally(() => {
        if (entry.attaching === pending) entry.attaching = undefined;
      });
    entry.attaching = pending;
    return pending;
  }

  #handleEvent(entry: Entry<S>, attachment: TerminalAttachmentLike, event: AttachmentEvent): void {
    if (event.type === "resizeOwnership") {
      if (entry.resizeOwner !== event.active) {
        entry.resizeOwner = event.active;
        if (entry.attachment === attachment) this.#applyGrid(entry);
        this.#resizeOwnershipRevision += 1;
        for (const listener of this.#resizeOwnershipListeners) listener();
      }
      return;
    }
    if (!entry.surface || entry.attachment !== attachment) return;
    if (event.type === "inputDelivery") {
      // A notice stands until the user's next confirmed input shows they have
      // moved on; a failure notice stays because input cannot be confirmed.
      const notice = event.state === "uncertain" ? { notice: "Input delivery unconfirmed. Check the terminal before sending again." }
        : event.state === "confirmed" && entry.presentation.phase !== "failed" ? { notice: undefined } : {};
      this.#present(entry, { input: event.state, ...notice });
      return;
    }
    if (event.type === "gap") {
      entry.tail.clear();
      this.#present(entry, { notice: "Some output was skipped while this client was catching up." });
      return;
    }
    if (event.type === "inputRejected") {
      this.#present(entry, { notice: event.message, input: "uncertain" });
      return;
    }
    if (event.type === "state") {
      entry.batcher?.flush();
      if (event.state !== "connected") entry.replay?.cancel();
      this.#present(entry, { phase: event.state === "connected" || event.state === "connecting" ? "connecting" : "reconnecting", progress: undefined });
      return;
    }
    const bytes = new Uint8Array(event.data);
    if (event.kind === KIND_ACK) { entry.replay?.begin(bytes); return; }
    if (event.kind === KIND_RESIZE) {
      // Grid frames hold renderer credit like output but are never startup replay bytes.
      attachment.acknowledge(bytes.length, false);
      const grid = decodeGrid(bytes);
      if (grid && !entry.replay?.acceptGrid(grid)) this.#reportGrid(entry, grid);
      return;
    }
    if (event.kind === KIND_REPLAY_OUTPUT && entry.replay?.accept(bytes)) {
      // Staging is separately bounded to 1 MiB. Release transport credit now so
      // a replay larger than the renderer credit window can finish atomically.
      attachment.acknowledge(bytes.length, true);
      return;
    }
    if (event.kind === KIND_OUTPUT || event.kind === KIND_REPLAY_OUTPUT) {
      entry.replay?.flush();
      this.#write(entry, bytes, () => attachment.acknowledge(bytes.length, event.kind === KIND_REPLAY_OUTPUT));
      this.#present(entry, { phase: "live", progress: undefined });
    } else if (event.kind === KIND_GAP) {
      if (!entry.replay?.accept()) entry.tail.clear();
      this.#present(entry, { notice: "Earlier terminal output is no longer available in this view." });
    } else if (event.kind === KIND_EOF) {
      entry.replay?.accept();
      entry.replay?.flush();
      entry.batcher?.flush();
      this.#present(entry, { phase: "exited", progress: undefined });
    } else if (event.kind === KIND_ERROR) {
      this.#present(entry, { phase: "failed", notice: decoder.decode(event.data) });
    }
  }

  #reportGrid(entry: Entry<S>, grid: TerminalGrid): void {
    entry.grid = grid;
    this.#applyGrid(entry);
  }

  /// Only a client that does not size the PTY renders at the daemon's grid: Claude
  /// and other inline TUIs redraw with relative cursor moves laid out for that grid,
  /// so any other size stacks every frame below the last. The change goes through
  /// the batcher so it lands between the bytes laid out before and after it.
  #applyGrid(entry: Entry<S>): void {
    const surface = entry.surface;
    if (!surface?.pinGrid || !entry.batcher) return;
    const grid = entry.resizeOwner === false ? entry.grid : undefined;
    if (grid?.rows === entry.pinnedGrid?.rows && grid?.cols === entry.pinnedGrid?.cols) return;
    entry.pinnedGrid = grid;
    entry.batcher.barrier(() => { if (entry.surface === surface) surface.pinGrid?.(grid); });
  }

  #write(entry: Entry<S>, bytes: Uint8Array, done: () => void): void {
    entry.tail.append(bytes);
    if (entry.presentation.blank && hasVisibleOutput(entry.tail.snapshot())) this.#present(entry, { blank: undefined });
    if (entry.presentation.reading !== undefined) this.#present(entry, { unread: true });
    entry.batcher?.push(bytes, () => {
      done();
      const measurement = entry.measurement;
      if (!measurement) return;
      entry.measurement = undefined;
      clearTimeout(measurement.timeout);
      requestAnimationFrame(() => requestAnimationFrame(() => measurement.resolve(performance.now() - measurement.started)));
    });
  }

  #disposeRuntime(entry: Entry<S>): void {
    if (entry.measurement) {
      clearTimeout(entry.measurement.timeout);
      entry.measurement.reject(new Error("terminal disposed during latency measurement"));
      entry.measurement = undefined;
    }
    this.#detachAttachment(entry);
    entry.removeErrorListener?.();
    entry.removeErrorListener = undefined;
    entry.surface?.dispose();
    entry.surface = undefined;
    entry.surfaceReady = false;
    entry.rendererFailed = false;
    entry.readRevision++;
    entry.dimensions = undefined;
    entry.pinnedGrid = undefined;
    entry.mountToken = undefined;
    entry.mounted = false;
  }

  #detachAttachment(entry: Entry<S>): void {
    entry.batcher?.flush();
    entry.replay?.cancel();
    entry.attachment?.dispose();
    entry.attachment = undefined;
    entry.attaching = undefined;
    entry.grid = undefined;
    if (entry.resizeOwner !== undefined) {
      entry.resizeOwner = undefined;
      this.#resizeOwnershipRevision += 1;
      for (const listener of this.#resizeOwnershipListeners) listener();
    }
  }

  #disposeEntry(entry: Entry<S>): void {
    this.#disposeRuntime(entry);
  }
}
