import {
  ACCESS_PROTOCOL_IDENTITY,
  CONTRACT_IDENTITY,
  controlRequestTimeoutMs,
  TermLoopControlError,
  validateEventPayload,
  validateMethodResult,
  type AccessAuthenticate,
  type AccessDeviceScope,
  type AccessPairExchange,
  type AccessPaired,
  type AccessProtocolError,
  type ControlRequest,
  type ControlResponse,
  type Method,
  type ParamsFor,
  type ProjectionInvalidatedPayload,
  type ResultFor,
  type SocketFactory,
  type SocketLike,
} from "@termloop/contract/current";
import { accessProofTranscript, asAccessError, asAuthenticated, asChallenge, asPairChallenge, asPaired } from "./access-protocol.js";

/** The two access-plane WebSockets the dashboard opens, both on the origin
    that served it (the daemon serves the bundle behind its HTTPS proxy). */
export type AccessEndpoints = Readonly<{ pairUrl: string; controlUrl: string; terminalUrl: string }>;

export function sameOriginEndpoints(location: Readonly<{ protocol: string; host: string }>): AccessEndpoints {
  const scheme = location.protocol === "https:" ? "wss:" : "ws:";
  return {
    pairUrl: `${scheme}//${location.host}/pair`,
    controlUrl: `${scheme}//${location.host}/control`,
    terminalUrl: `${scheme}//${location.host}/terminal`,
  };
}

/** Why pairing or authentication did not complete. `retryable` failures are
    the network or a daemon that is briefly not accepting; the others need a
    person (a new code, a new pairing, or a reload). */
export type AccessFailureKind =
  | "invalidInput"
  | "pairingDenied"
  | "pairingLimited"
  | "fingerprintChanged"
  | "credentialRejected"
  | "versionMismatch"
  | "unreachable"
  | "protocol";

export class AccessFailure extends Error {
  constructor(readonly kind: AccessFailureKind, message: string) {
    super(message);
    this.name = "AccessFailure";
  }

  get retryable(): boolean {
    return this.kind === "unreachable";
  }
}

const HANDSHAKE_TIMEOUT_MS = 10_000;

type Timers = Readonly<{
  setTimer: (callback: () => void, delayMs: number) => unknown;
  clearTimer: (handle: unknown) => void;
}>;

const DEFAULT_TIMERS: Timers = {
  setTimer: (callback, delayMs) => setTimeout(callback, delayMs),
  clearTimer: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
};

/** Reads one socket as a queue of JSON text messages during the handshake,
    then hands every later message to a single consumer. */
class SocketReader {
  readonly #queue: unknown[] = [];
  #waiter: { resolve: (value: unknown) => void; reject: (error: Error) => void } | null = null;
  #ended: Error | null = null;
  #consumer: ((message: unknown) => void) | null = null;
  readonly #closeListeners: ((reason: string) => void)[] = [];

  constructor(readonly socket: SocketLike) {
    socket.addEventListener("message", (event: { data?: unknown }) => {
      if (typeof event.data !== "string") { this.#end(new Error("the server sent a binary message")); socket.close(); return; }
      let message: unknown;
      try { message = JSON.parse(event.data); } catch { this.#end(new Error("the server sent malformed JSON")); socket.close(); return; }
      if (this.#consumer) { this.#consumer(message); return; }
      if (this.#waiter) { const waiter = this.#waiter; this.#waiter = null; waiter.resolve(message); return; }
      this.#queue.push(message);
    });
    socket.addEventListener("error", () => this.#end(new Error("the connection failed")), { once: true });
    socket.addEventListener("close", () => this.#end(new Error("the connection closed")), { once: true });
  }

  next(timeoutMs: number, timers: Timers): Promise<unknown> {
    if (this.#queue.length) return Promise.resolve(this.#queue.shift());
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

  consume(consumer: (message: unknown) => void): void {
    this.#consumer = consumer;
    for (const message of this.#queue.splice(0)) consumer(message);
  }

  onClose(listener: (reason: string) => void): void {
    if (this.#ended) listener(this.#ended.message);
    else this.#closeListeners.push(listener);
  }

  get ended(): boolean {
    return this.#ended !== null;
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

function send(socket: SocketLike, message: object): void {
  try {
    socket.send(JSON.stringify(message));
  } catch {
    throw new AccessFailure("unreachable", "The connection to the server closed.");
  }
}

async function nextMessage(reader: SocketReader, timers: Timers, timeoutMs: number): Promise<unknown> {
  try {
    return await reader.next(timeoutMs, timers);
  } catch (error) {
    throw new AccessFailure("unreachable", `Can't reach the TermLoop server: ${error instanceof Error ? error.message : "connection failed"}.`);
  }
}

function pairingFailure(error: AccessProtocolError): AccessFailure {
  if (error.code === "unsupportedVersion" || error.code === "invalidMessage") {
    return new AccessFailure("versionMismatch", "The server did not accept this dashboard's pairing message. Reload the page to get the dashboard that matches the server.");
  }
  if (/attempt limit/i.test(error.message)) {
    return new AccessFailure("pairingLimited", "Too many pairing attempts on this server in the last minute. Wait a minute, then try again.");
  }
  if (/disabled/i.test(error.message)) {
    return new AccessFailure("unreachable", "Remote access is turned off on this server.");
  }
  return new AccessFailure("pairingDenied", "That code is wrong, already used, or expired. A code works once, for two minutes. Ask the server's owner for a new one.");
}

/** Exchanges a one-time pairing code for a device registration, over
    `/pair`. The first server seen is trusted (its fingerprint is returned to
    be pinned); the server must confirm the fingerprint it challenged with. */
export async function pairWithCode(options: Readonly<{
  socketFactory: SocketFactory;
  url: string;
  pairingCode: string;
  publicKey: string;
  timers?: Timers;
  timeoutMs?: number;
}>): Promise<AccessPaired> {
  const timers = options.timers ?? DEFAULT_TIMERS;
  const timeoutMs = options.timeoutMs ?? HANDSHAKE_TIMEOUT_MS;
  let socket: SocketLike;
  try {
    socket = options.socketFactory(options.url);
  } catch {
    throw new AccessFailure("unreachable", "Can't open a connection to the TermLoop server.");
  }
  const reader = new SocketReader(socket);
  try {
    const first = await nextMessage(reader, timers, timeoutMs);
    const refused = asAccessError(first);
    if (refused) throw pairingFailure(refused);
    const challenge = asPairChallenge(first);
    if (!challenge) throw new AccessFailure("protocol", "The server answered with something that is not a pairing challenge.");
    const exchange: AccessPairExchange = {
      kind: "pairExchange",
      protocolVersion: ACCESS_PROTOCOL_IDENTITY,
      pairingCode: options.pairingCode,
      publicKey: options.publicKey,
      serverFingerprint: challenge.serverFingerprint,
    };
    send(socket, exchange);
    const answer = await nextMessage(reader, timers, timeoutMs);
    const denied = asAccessError(answer);
    if (denied) throw pairingFailure(denied);
    const paired = asPaired(answer);
    if (!paired) throw new AccessFailure("protocol", "The server's pairing answer is not valid.");
    if (paired.serverFingerprint !== challenge.serverFingerprint) {
      throw new AccessFailure("fingerprintChanged", "The server's identity changed during pairing. Nothing was saved.");
    }
    return paired;
  } finally {
    socket.close();
  }
}

export function authenticationFailure(error: AccessProtocolError): AccessFailure {
  if (error.code === "revoked") return new AccessFailure("credentialRejected", "The server revoked this browser's access.");
  if (error.code === "unsupportedVersion" || error.code === "invalidMessage") {
    return new AccessFailure("versionMismatch", "The server did not accept this dashboard's sign-in message. Reload the page.");
  }
  // The daemon reports a revoked or unknown device, and a key that no longer
  // matches the device, as `unauthenticated` with these messages. Anything
  // else under that code (access turned off, a timeout) is temporary.
  if (error.code === "unauthenticated" && /unknown or revoked|proof is invalid/i.test(error.message)) {
    return new AccessFailure("credentialRejected", "The server no longer accepts this browser's key: the device was revoked or removed.");
  }
  return new AccessFailure("unreachable", /disabled/i.test(error.message)
    ? "Remote access is turned off on this server."
    : "The server did not complete sign-in.");
}

export type ProjectionInvalidation = Readonly<{ payload: ProjectionInvalidatedPayload }>;

/** An authenticated `/control` connection. Read-only by construction of its
    caller: it forwards whatever method it is given, and the daemon checks
    each call against the device's scope. */
export interface ControlConnection {
  readonly scope: AccessDeviceScope;
  call<M extends Method>(method: M, params: ParamsFor<M>): Promise<ResultFor<M>>;
  onInvalidation(listener: (payload: ProjectionInvalidatedPayload) => void): void;
  /** Called once, when the connection ends for any reason. */
  onClose(listener: (reason: string) => void): void;
  close(): void;
}

/** Opens `/control`, answers the server's challenge with a signature from the
    device key, and returns a connection whose calls carry the per-connection
    token. Refuses to sign for a server whose fingerprint differs from the
    pinned one, and for a control contract other than this bundle's. */
export async function openControlConnection(options: Readonly<{
  socketFactory: SocketFactory;
  url: string;
  deviceId: string;
  serverFingerprint: string;
  sign: (transcript: string) => Promise<string>;
  timers?: Timers;
  timeoutMs?: number;
}>): Promise<ControlConnection> {
  const timers = options.timers ?? DEFAULT_TIMERS;
  const timeoutMs = options.timeoutMs ?? HANDSHAKE_TIMEOUT_MS;
  let socket: SocketLike;
  try {
    socket = options.socketFactory(options.url);
  } catch {
    throw new AccessFailure("unreachable", "Can't open a connection to the TermLoop server.");
  }
  const reader = new SocketReader(socket);
  let token: string;
  let scope: AccessDeviceScope;
  try {
    const first = await nextMessage(reader, timers, timeoutMs);
    const refused = asAccessError(first);
    if (refused) throw authenticationFailure(refused);
    const challenge = asChallenge(first);
    if (!challenge) throw new AccessFailure("protocol", "The server answered with something that is not a sign-in challenge.");
    if (challenge.controlProtocolVersion !== CONTRACT_IDENTITY) {
      throw new AccessFailure("versionMismatch", "The server runs a different TermLoop version than this page. Reload the page to get the matching dashboard.");
    }
    if (challenge.serverFingerprint !== options.serverFingerprint) {
      throw new AccessFailure("fingerprintChanged", "This server's identity is not the one this browser paired with.");
    }
    const signature = await options.sign(accessProofTranscript(challenge.serverFingerprint, "control", challenge.nonce));
    const authenticate: AccessAuthenticate = {
      kind: "authenticate",
      protocolVersion: ACCESS_PROTOCOL_IDENTITY,
      deviceId: options.deviceId,
      signature,
    };
    send(socket, authenticate);
    const answer = await nextMessage(reader, timers, timeoutMs);
    const denied = asAccessError(answer);
    if (denied) throw authenticationFailure(denied);
    const authenticated = asAuthenticated(answer, options.deviceId);
    if (!authenticated) throw new AccessFailure("protocol", "The server's sign-in answer is not valid.");
    token = authenticated.connectionToken;
    scope = authenticated.scope;
  } catch (error) {
    socket.close();
    throw error;
  }
  return new AuthenticatedControl(socket, reader, token, scope, timers);
}

type Pending = Readonly<{
  method: Method;
  resolve: (value: unknown) => void;
  reject: (error: Error) => void;
  timer: unknown;
}>;

class AuthenticatedControl implements ControlConnection {
  #counter = 0;
  readonly #pending = new Map<string, Pending>();
  readonly #invalidationListeners: ((payload: ProjectionInvalidatedPayload) => void)[] = [];

  constructor(
    private readonly socket: SocketLike,
    private readonly reader: SocketReader,
    private readonly token: string,
    readonly scope: AccessDeviceScope,
    private readonly timers: Timers,
  ) {
    reader.consume((message) => this.#receive(message));
    reader.onClose(() => this.#rejectAll());
  }

  call<M extends Method>(method: M, params: ParamsFor<M>): Promise<ResultFor<M>> {
    if (this.reader.ended) return Promise.reject(new TermLoopControlError("the connection closed", undefined, undefined));
    const id = `web-${++this.#counter}`;
    return new Promise<ResultFor<M>>((resolve, reject) => {
      const timer = this.timers.setTimer(() => {
        if (!this.#pending.delete(id)) return;
        reject(new TermLoopControlError(`${method} timed out`, undefined, undefined));
      }, controlRequestTimeoutMs(method));
      this.#pending.set(id, { method, resolve: resolve as (value: unknown) => void, reject, timer });
      const request: ControlRequest = { id, protocolVersion: CONTRACT_IDENTITY, token: this.token, method, params: params as object };
      try {
        this.socket.send(JSON.stringify(request));
      } catch {
        this.#settle(id)?.reject(new TermLoopControlError("the connection closed", undefined, undefined));
      }
    });
  }

  onInvalidation(listener: (payload: ProjectionInvalidatedPayload) => void): void {
    this.#invalidationListeners.push(listener);
  }

  onClose(listener: (reason: string) => void): void {
    this.reader.onClose(listener);
  }

  close(): void {
    this.socket.close();
  }

  #settle(id: string): Pending | undefined {
    const pending = this.#pending.get(id);
    if (!pending) return undefined;
    this.#pending.delete(id);
    this.timers.clearTimer(pending.timer);
    return pending;
  }

  #receive(message: unknown): void {
    if (typeof message !== "object" || message === null || Array.isArray(message)) return;
    const value = message as Record<string, unknown>;
    if (typeof value["id"] === "string") {
      const response = value as unknown as ControlResponse;
      const pending = this.#settle(response.id);
      if (!pending) return;
      if (response.ok !== true) {
        pending.reject(new TermLoopControlError(response.error?.message ?? "request failed", response.error?.code, response.error?.details, response.error?.playbookExit));
      } else if (!validateMethodResult(pending.method, response.result)) {
        pending.reject(new TermLoopControlError(`${pending.method} returned an invalid result`, "invalidMessage", undefined));
      } else {
        pending.resolve(response.result);
      }
      return;
    }
    if (value["event"] === "projection.invalidated" && validateEventPayload("projection.invalidated", value["payload"])) {
      const payload = value["payload"] as ProjectionInvalidatedPayload;
      for (const listener of this.#invalidationListeners) listener(payload);
    }
  }

  #rejectAll(): void {
    for (const id of [...this.#pending.keys()]) {
      this.#settle(id)?.reject(new TermLoopControlError("the connection closed", undefined, undefined));
    }
  }
}
