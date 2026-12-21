import { ACCESS_PROTOCOL_IDENTITY, CONTRACT_IDENTITY, type AccessAuthenticate } from "@termloop/contract/current";
import { AccessFailure, authenticationFailure } from "../../access/access-connection.js";
import { accessProofTranscript, asAccessError, asAuthenticated, asChallenge } from "../../access/access-protocol.js";
import {
  decodeGrid,
  decodeServerFrame,
  encodeTerminalToken,
  encodeWatchFrame,
  isMarker,
  KIND_ACK,
  KIND_ATTACH,
  KIND_DETACH,
  KIND_EOF,
  KIND_ERROR,
  KIND_GAP,
  KIND_OUTPUT,
  KIND_REPLAY_OUTPUT,
  KIND_RESIZE,
  TERMINAL_AUTH_OK,
  TERMINAL_AUTH_REFUSED,
} from "./watch-frames.js";

/** A browser WebSocket as the terminal watch uses it. `binaryType` is set to
    `arraybuffer` before anything arrives. */
export type WatchSocket = {
  binaryType: string;
  addEventListener(type: "open" | "message" | "error" | "close", listener: (event: any) => void, options?: { once?: boolean }): void;
  send(data: string | Uint8Array<ArrayBuffer>): void;
  close(): void;
};

export type WatchSocketFactory = (url: string) => WatchSocket;

/** What a watched terminal reports, in order. */
export type WatchFrameEvent =
  | Readonly<{ kind: "attached" }>
  | Readonly<{ kind: "grid"; rows: number; cols: number }>
  | Readonly<{ kind: "output"; bytes: Uint8Array; replay: boolean }>
  /** Output was dropped between the daemon and this page. */
  | Readonly<{ kind: "gap" }>
  /** The session's process ended. */
  | Readonly<{ kind: "ended" }>
  /** The daemon refused the attach or reported an error for it. */
  | Readonly<{ kind: "refused"; message: string }>;

export interface TerminalWatch {
  /** Detaches (one Detach frame) and closes the socket. Idempotent. */
  close(): void;
  /** Called once, when the socket ends for any reason other than `close`. */
  onClose(listener: (reason: string) => void): void;
}

type Timers = Readonly<{
  setTimer: (callback: () => void, delayMs: number) => unknown;
  clearTimer: (handle: unknown) => void;
}>;

const DEFAULT_TIMERS: Timers = {
  setTimer: (callback, delayMs) => setTimeout(callback, delayMs),
  clearTimer: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
};

const HANDSHAKE_TIMEOUT_MS = 10_000;

type Incoming = Readonly<{ text: string }> | Readonly<{ bytes: Uint8Array }>;

function toBytes(data: unknown): Uint8Array | null {
  if (data instanceof ArrayBuffer) return new Uint8Array(data);
  if (ArrayBuffer.isView(data)) return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  return null;
}

/** Reads the socket as a queue during the handshake, then hands every later
    message to one consumer. */
class WatchReader {
  readonly #queue: Incoming[] = [];
  #waiter: { resolve: (value: Incoming) => void; reject: (error: Error) => void } | null = null;
  #ended: Error | null = null;
  #consumer: ((message: Incoming) => void) | null = null;
  readonly #closeListeners: ((reason: string) => void)[] = [];

  constructor(socket: WatchSocket) {
    socket.addEventListener("message", (event: { data?: unknown }) => {
      const bytes = typeof event.data === "string" ? null : toBytes(event.data);
      const message: Incoming | null = typeof event.data === "string" ? { text: event.data } : bytes ? { bytes } : null;
      if (!message) return;
      if (this.#consumer) { this.#consumer(message); return; }
      if (this.#waiter) { const waiter = this.#waiter; this.#waiter = null; waiter.resolve(message); return; }
      this.#queue.push(message);
    });
    socket.addEventListener("error", () => this.#end(new Error("the connection failed")), { once: true });
    socket.addEventListener("close", () => this.#end(new Error("the connection closed")), { once: true });
  }

  next(timeoutMs: number, timers: Timers): Promise<Incoming> {
    if (this.#queue.length) return Promise.resolve(this.#queue.shift()!);
    if (this.#ended) return Promise.reject(this.#ended);
    return new Promise((resolve, reject) => {
      const timer = timers.setTimer(() => {
        this.#waiter = null;
        reject(new Error("the server did not answer in time"));
      }, timeoutMs);
      this.#waiter = {
        resolve: (value) => { timers.clearTimer(timer); resolve(value); },
        reject: (error) => { timers.clearTimer(timer); reject(error); },
      };
    });
  }

  consume(consumer: (message: Incoming) => void): void {
    this.#consumer = consumer;
    for (const message of this.#queue.splice(0)) consumer(message);
  }

  onClose(listener: (reason: string) => void): void {
    if (this.#ended) listener(this.#ended.message);
    else this.#closeListeners.push(listener);
  }

  #end(error: Error): void {
    if (this.#ended) return;
    this.#ended = error;
    const waiter = this.#waiter;
    this.#waiter = null;
    waiter?.reject(error);
    for (const listener of this.#closeListeners.splice(0)) listener(error.message);
  }
}

/** Every byte this dashboard writes to a `/terminal` socket goes through one
    of these four methods: the JSON sign-in answer, the token frame, Attach
    and Detach. There is no other send path, so no Input, Resize, Focus or
    any other frame that changes a session or claims its size can leave. */
class WatchWire {
  #sequence = 1;
  constructor(private readonly socket: WatchSocket) {}

  authenticate(message: AccessAuthenticate): void { this.#send(JSON.stringify(message)); }
  token(connectionToken: string): void { this.#send(encodeTerminalToken(connectionToken)); }
  attach(sessionId: string, epoch: number): void { this.#send(encodeWatchFrame(KIND_ATTACH, sessionId, epoch, this.#sequence++)); }
  detach(sessionId: string, epoch: number): void { this.#send(encodeWatchFrame(KIND_DETACH, sessionId, epoch, this.#sequence++)); }

  #send(data: string | Uint8Array<ArrayBuffer>): void {
    try {
      this.socket.send(data);
    } catch {
      throw new AccessFailure("unreachable", "The connection to the server closed.");
    }
  }
}

function errorText(payload: Uint8Array): string {
  return new TextDecoder("utf-8", { fatal: false }).decode(payload.subarray(0, 300));
}

/** Opens `/terminal`, signs in with the device key exactly as `/control`
    does (channel `terminal`), binds the socket with the issued token, and
    attaches to one Session to read its replay and live output. Every frame
    for another Session or epoch is ignored. */
export async function openTerminalWatch(options: Readonly<{
  socketFactory: WatchSocketFactory;
  url: string;
  deviceId: string;
  serverFingerprint: string;
  sign: (transcript: string) => Promise<string>;
  sessionId: string;
  epoch: number;
  onFrame: (event: WatchFrameEvent) => void;
  timers?: Timers;
  timeoutMs?: number;
}>): Promise<TerminalWatch> {
  const timers = options.timers ?? DEFAULT_TIMERS;
  const timeoutMs = options.timeoutMs ?? HANDSHAKE_TIMEOUT_MS;
  let socket: WatchSocket;
  try {
    socket = options.socketFactory(options.url);
    socket.binaryType = "arraybuffer";
  } catch {
    throw new AccessFailure("unreachable", "Can't open a terminal connection to the TermLoop server.");
  }
  const reader = new WatchReader(socket);
  const wire = new WatchWire(socket);
  const next = async (): Promise<Incoming> => {
    try {
      return await reader.next(timeoutMs, timers);
    } catch (error) {
      throw new AccessFailure("unreachable", `Can't reach the TermLoop server: ${error instanceof Error ? error.message : "connection failed"}.`);
    }
  };
  const json = (message: Incoming): unknown => {
    if (!("text" in message)) throw new AccessFailure("protocol", "The server sent a binary message during sign-in.");
    try { return JSON.parse(message.text); } catch { throw new AccessFailure("protocol", "The server sent malformed JSON."); }
  };
  const refusal = (value: unknown): Error | null => {
    const error = asAccessError(value);
    return error ? authenticationFailure(error) : null;
  };
  try {
    const first = json(await next());
    const refusedFirst = refusal(first);
    if (refusedFirst) throw refusedFirst;
    const challenge = asChallenge(first, "terminal");
    if (!challenge) throw new AccessFailure("protocol", "The server answered with something that is not a terminal sign-in challenge.");
    if (challenge.controlProtocolVersion !== CONTRACT_IDENTITY) {
      throw new AccessFailure("versionMismatch", "The server runs a different TermLoop version than this page. Reload the page to get the matching dashboard.");
    }
    if (challenge.serverFingerprint !== options.serverFingerprint) {
      throw new AccessFailure("fingerprintChanged", "This server's identity is not the one this browser paired with.");
    }
    const signature = await options.sign(accessProofTranscript(challenge.serverFingerprint, "terminal", challenge.nonce));
    wire.authenticate({ kind: "authenticate", protocolVersion: ACCESS_PROTOCOL_IDENTITY, deviceId: options.deviceId, signature });
    const answer = json(await next());
    const denied = refusal(answer);
    if (denied) throw denied;
    const authenticated = asAuthenticated(answer, options.deviceId);
    if (!authenticated) throw new AccessFailure("protocol", "The server's sign-in answer is not valid.");
    wire.token(authenticated.connectionToken);
    const bound = await next();
    if (!("bytes" in bound) || !isMarker(bound.bytes, TERMINAL_AUTH_OK)) {
      throw new AccessFailure("protocol", "bytes" in bound && isMarker(bound.bytes, TERMINAL_AUTH_REFUSED)
        ? "The server did not accept this terminal connection."
        : "The server's terminal answer is not valid.");
    }
    wire.attach(options.sessionId, options.epoch);
  } catch (error) {
    socket.close();
    throw error;
  }

  let closed = false;
  reader.consume((message) => {
    if (closed || !("bytes" in message)) return;
    const frame = decodeServerFrame(message.bytes);
    if (!frame || frame.sessionId !== options.sessionId.toLowerCase() || frame.epoch !== options.epoch) return;
    switch (frame.kind) {
      case KIND_ACK: options.onFrame({ kind: "attached" }); break;
      case KIND_RESIZE: {
        const grid = decodeGrid(frame.payload);
        if (grid) options.onFrame({ kind: "grid", ...grid });
        break;
      }
      case KIND_OUTPUT:
      case KIND_REPLAY_OUTPUT:
        options.onFrame({ kind: "output", bytes: frame.payload, replay: frame.kind === KIND_REPLAY_OUTPUT });
        break;
      case KIND_GAP: options.onFrame({ kind: "gap" }); break;
      case KIND_EOF: options.onFrame({ kind: "ended" }); break;
      case KIND_ERROR: options.onFrame({ kind: "refused", message: errorText(frame.payload) }); break;
      // Resize ownership and anything newer is not this page's business.
      default: break;
    }
  });
  return {
    close() {
      if (closed) return;
      closed = true;
      try { wire.detach(options.sessionId, options.epoch); } catch { /* already gone */ }
      socket.close();
    },
    onClose(listener) {
      reader.onClose((reason) => { if (!closed) listener(reason); });
    },
  };
}
