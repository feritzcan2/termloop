import {
  ACCESS_PROTOCOL_IDENTITY,
  CONTRACT_IDENTITY,
  type AccessDeviceScope,
  type ErrorCode,
  type PlaybookExitProblemDto,
  type ProjectionTopic,
  type SocketLike,
} from "@termloop/contract/current";
import { base64UrlEncode } from "../src/renderer/access/access-protocol.js";

/** A stand-in for the daemon's access plane (`/pair`, `/control`) behind
    fake sockets: it speaks the access.v1 handshake, verifies Ed25519 proofs
    with node's WebCrypto exactly as the daemon does, and answers control
    requests from per-method handlers. Every message a client sends is kept
    for assertions. */

const subtle = globalThis.crypto.subtle;

export type Handler = (params: Record<string, unknown>) => unknown;

export class ControlFailure {
  constructor(readonly code: ErrorCode, readonly message: string, readonly playbookExit?: PlaybookExitProblemDto) {}
}

type Device = { deviceId: string; publicKey: string; scope: AccessDeviceScope; revoked: boolean };

export function fromBase64Url(value: string): Uint8Array<ArrayBuffer> {
  const binary = atob(value.replace(/-/g, "+").replace(/_/g, "/"));
  return Uint8Array.from(binary, (char) => char.charCodeAt(0));
}

let deviceCounter = 0;

export class FakeSocket implements SocketLike {
  readonly #listeners = new Map<string, { listener: (event: any) => void; once: boolean }[]>();
  closed = false;
  readonly received: Record<string, unknown>[] = [];
  onClientMessage: (message: Record<string, unknown>) => void = () => undefined;

  constructor(readonly url: string) {}

  addEventListener(type: "open" | "message" | "error" | "close", listener: (event: any) => void, options?: { once?: boolean }): void {
    const list = this.#listeners.get(type) ?? [];
    list.push({ listener, once: options?.once === true });
    this.#listeners.set(type, list);
  }

  send(data: string): void {
    if (this.closed) throw new Error("socket is closed");
    const message = JSON.parse(data) as Record<string, unknown>;
    this.received.push(message);
    queueMicrotask(() => this.onClientMessage(message));
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    queueMicrotask(() => this.#fire("close", {}));
  }

  /** Server side: deliver a message to the client. */
  serverSend(message: unknown): void {
    if (this.closed) return;
    this.#fire("message", { data: JSON.stringify(message) });
  }

  serverSendRaw(data: unknown): void {
    if (!this.closed) this.#fire("message", { data });
  }

  #fire(type: string, event: unknown): void {
    const list = this.#listeners.get(type) ?? [];
    this.#listeners.set(type, list.filter((entry) => !entry.once));
    for (const entry of list) entry.listener(event);
  }
}

export class FakeAccessServer {
  fingerprint = `sha256:${"ab".repeat(32)}`;
  controlProtocolVersion: string = CONTRACT_IDENTITY;
  readonly devices = new Map<string, Device>();
  readonly codes = new Map<string, { scope: AccessDeviceScope; expired: boolean }>();
  readonly sockets: FakeSocket[] = [];
  readonly handlers = new Map<string, Handler>();
  /** Every control method any client called, in order. */
  readonly calls: string[] = [];
  /** When true, new sockets fail immediately (daemon down). */
  down = false;
  pairingRateLimited = false;
  /** Overrides the `paired` answer's fingerprint (a server that lies). */
  pairedFingerprint: string | null = null;
  readonly #subscriptions = new Map<FakeSocket, ProjectionTopic[]>();
  readonly #deviceOf = new Map<FakeSocket, string>();

  readonly factory = (url: string): SocketLike => {
    const socket = new FakeSocket(url);
    this.sockets.push(socket);
    queueMicrotask(() => {
      if (this.down) { socket.close(); return; }
      if (url.endsWith("/pair")) this.#pair(socket);
      else if (url.endsWith("/control")) void this.#control(socket);
      else socket.close();
    });
    return socket;
  };

  issueCode(code: string, scope: AccessDeviceScope = "readOnly"): void {
    this.codes.set(code, { scope, expired: false });
  }

  handle(method: string, handler: Handler): void {
    this.handlers.set(method, handler);
  }

  deny(method: string): void {
    this.handlers.set(method, () => new ControlFailure("capabilityDenied", `${method} is not allowed for this device`));
  }

  /** Revokes a device and closes its open control connections, as the
      daemon does. */
  revoke(deviceId: string): void {
    const device = this.devices.get(deviceId);
    if (device) device.revoked = true;
    for (const [socket, owner] of this.#deviceOf) if (owner === deviceId) socket.close();
  }

  dropAll(): void {
    for (const socket of this.sockets) socket.close();
  }

  invalidate(topics: ProjectionTopic[]): void {
    for (const [socket, subscribed] of this.#subscriptions) {
      if (socket.closed || !topics.some((topic) => subscribed.includes(topic))) continue;
      socket.serverSend({ protocolVersion: CONTRACT_IDENTITY, event: "projection.invalidated", payload: { topics, stateRevision: 2, observationSequence: 2 } });
    }
  }

  openControlSockets(): FakeSocket[] {
    return this.sockets.filter((socket) => socket.url.endsWith("/control") && !socket.closed);
  }

  #error(socket: FakeSocket, code: string, message: string): void {
    socket.serverSend({ kind: "error", protocolVersion: ACCESS_PROTOCOL_IDENTITY, code, message });
    socket.close();
  }

  #pair(socket: FakeSocket): void {
    const fingerprint = this.fingerprint;
    socket.serverSend({ kind: "pairChallenge", protocolVersion: ACCESS_PROTOCOL_IDENTITY, serverFingerprint: fingerprint });
    socket.onClientMessage = (message) => {
      socket.onClientMessage = () => undefined;
      if (message["kind"] !== "pairExchange" || message["protocolVersion"] !== ACCESS_PROTOCOL_IDENTITY) {
        this.#error(socket, "unsupportedVersion", "access protocol version is unsupported");
        return;
      }
      if (message["serverFingerprint"] !== fingerprint) {
        this.#error(socket, "pairingDenied", "server fingerprint does not match the pairing invitation");
        return;
      }
      if (this.pairingRateLimited) { this.#error(socket, "pairingDenied", "pairing attempt limit exceeded"); return; }
      const code = String(message["pairingCode"]);
      const invitation = this.codes.get(code);
      this.codes.delete(code);
      if (!invitation || invitation.expired) { this.#error(socket, "pairingDenied", "pairing invitation is invalid or expired"); return; }
      const deviceId = (++deviceCounter).toString(16).padStart(32, "0");
      this.devices.set(deviceId, { deviceId, publicKey: String(message["publicKey"]), scope: invitation.scope, revoked: false });
      socket.serverSend({
        kind: "paired",
        protocolVersion: ACCESS_PROTOCOL_IDENTITY,
        deviceId,
        scope: invitation.scope,
        serverFingerprint: this.pairedFingerprint ?? fingerprint,
      });
      socket.close();
    };
  }

  async #control(socket: FakeSocket): Promise<void> {
    const nonce = base64UrlEncode(globalThis.crypto.getRandomValues(new Uint8Array(32)));
    const fingerprint = this.fingerprint;
    let token: string | null = null;
    let queue = Promise.resolve();
    socket.onClientMessage = (message) => {
      queue = queue.then(async () => {
        if (socket.closed) return;
        if (token === null) {
          const device = this.devices.get(String(message["deviceId"]));
          if (message["kind"] !== "authenticate" || !device || device.revoked) {
            this.#error(socket, "unauthenticated", "device is unknown or revoked");
            return;
          }
          const key = await subtle.importKey("raw", fromBase64Url(device.publicKey), { name: "Ed25519" }, false, ["verify"]);
          const transcript = new TextEncoder().encode(`tl-access-v1|${fingerprint}|control|${nonce}`);
          const valid = await subtle.verify({ name: "Ed25519" }, key, fromBase64Url(String(message["signature"])), transcript);
          if (!valid) { this.#error(socket, "unauthenticated", "device proof is invalid"); return; }
          token = "c".repeat(64);
          this.#deviceOf.set(socket, device.deviceId);
          socket.serverSend({ kind: "authenticated", protocolVersion: ACCESS_PROTOCOL_IDENTITY, deviceId: device.deviceId, scope: device.scope, connectionToken: token });
          return;
        }
        const id = String(message["id"]);
        const method = String(message["method"]);
        this.calls.push(method);
        if (message["token"] !== token || message["protocolVersion"] !== CONTRACT_IDENTITY) {
          socket.serverSend({ id, ok: false, error: { code: "unauthenticated", message: "bad token" } });
          return;
        }
        const params = (message["params"] ?? {}) as Record<string, unknown>;
        if (!paramsMatchSchema(method, params)) {
          socket.serverSend({ id, ok: false, error: { code: "invalidMessage", message: "params do not match the method schema" } });
          return;
        }
        const handler = this.handlers.get(method);
        const result = handler ? await handler(params) : new ControlFailure("methodNotFound", `${method} is unknown`);
        if (result instanceof ControlFailure) {
          socket.serverSend({ id, ok: false, error: { code: result.code, message: result.message, ...(result.playbookExit ? { playbookExit: result.playbookExit } : {}) } });
          return;
        }
        if (method === "control.subscribe") this.#subscriptions.set(socket, params["topics"] as ProjectionTopic[]);
        socket.serverSend({ id, ok: true, result });
      });
    };
    socket.serverSend({
      kind: "challenge",
      protocolVersion: ACCESS_PROTOCOL_IDENTITY,
      controlProtocolVersion: this.controlProtocolVersion,
      channel: "control",
      nonce,
      serverFingerprint: fingerprint,
    });
  }
}

/** The generated contract has no params validator; these mirror the schema
    rules the daemon enforces for the dashboard's paged read. */
function paramsMatchSchema(method: string, params: Record<string, unknown>): boolean {
  if (method !== "task.list") return true;
  const allowed = new Set(["projectId", "archiveScope", "status", "taskIds", "cursor", "limit"]);
  if (Object.keys(params).some((key) => !allowed.has(key))) return false;
  if (typeof params["projectId"] !== "string" || !["active", "archived", "all"].includes(String(params["archiveScope"]))) return false;
  const limit = params["limit"];
  return limit === undefined || (Number.isInteger(limit) && (limit as number) >= 1 && (limit as number) <= 100);
}

/** Lets queued microtasks, WebCrypto work and socket events settle. */
export async function settle(rounds = 20): Promise<void> {
  for (let index = 0; index < rounds; index += 1) await new Promise((resolve) => setTimeout(resolve, 0));
}

/** Timers the tests advance by hand. */
export class ManualTimers {
  now = 0;
  #next = 1;
  readonly #timers = new Map<number, { at: number; callback: () => void }>();

  readonly setTimer = (callback: () => void, delayMs: number): unknown => {
    const handle = this.#next++;
    this.#timers.set(handle, { at: this.now + delayMs, callback });
    return handle;
  };

  readonly clearTimer = (handle: unknown): void => {
    this.#timers.delete(handle as number);
  };

  /** Delays of the timers currently pending, relative to now. */
  pending(): number[] {
    return [...this.#timers.values()].map((timer) => timer.at - this.now).sort((a, b) => a - b);
  }

  async advance(ms: number): Promise<void> {
    const until = this.now + ms;
    for (;;) {
      await settle();
      const due = [...this.#timers.entries()].filter(([, timer]) => timer.at <= until).sort((a, b) => a[1].at - b[1].at)[0];
      if (!due) break;
      this.#timers.delete(due[0]);
      this.now = due[1].at;
      due[1].callback();
    }
    this.now = until;
    await settle();
  }
}
