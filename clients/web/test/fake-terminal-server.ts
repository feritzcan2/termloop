import { ACCESS_PROTOCOL_IDENTITY, CONTRACT_IDENTITY } from "@termloop/contract/current";
import { base64UrlEncode } from "../src/renderer/access/access-protocol.js";
import type { WatchSocket } from "../src/renderer/transport/terminal/watch-connection.js";
import { fromBase64Url, type FakeAccessServer } from "./fake-access-server.js";

/** A stand-in for the daemon's `/terminal` endpoint: the access.v1
    handshake with channel `terminal`, the `TL01`+token binding, and frames
    laid out exactly as `modules/terminal-wire` does (independently of the
    dashboard's own encoder). Every message a client sends is recorded raw. */

const subtle = globalThis.crypto.subtle;
const TOKEN = "d".repeat(64);

/** Frame kinds by their Rust names, for assertions. */
export const KINDS = {
  Input: 1, Output: 2, Resize: 3, Gap: 4, Eof: 5, ReplayOutput: 6, Attach: 10, Ack: 11, Error: 12,
  Focus: 13, ResizeOwnership: 14, Detach: 15, InputAck: 16, EnableInputAck: 17,
} as const;

export type ClientFrame = Readonly<{ sessionId: string; epoch: bigint; sequence: bigint; kind: number; payload: Uint8Array }>;

/** The Rust `encode_terminal_frame`, written out longhand. */
export function rustFrame(sessionId: string, epoch: number, sequence: number, kind: number, payload: Uint8Array = new Uint8Array(0)): Uint8Array<ArrayBuffer> {
  const bytes = new Uint8Array(41 + payload.byteLength);
  bytes.set([0x54, 0x4c, 0x30, 0x31]);
  const hex = sessionId.replaceAll("-", "");
  for (let index = 0; index < 16; index += 1) bytes[4 + index] = Number.parseInt(hex.slice(index * 2, index * 2 + 2), 16);
  const view = new DataView(bytes.buffer);
  view.setBigUint64(20, BigInt(epoch));
  view.setBigUint64(28, BigInt(sequence));
  bytes[36] = kind;
  view.setUint32(37, payload.byteLength);
  bytes.set(payload, 41);
  return bytes;
}

/** The Rust `decode_terminal_frame`. */
export function rustDecode(bytes: Uint8Array): ClientFrame | null {
  if (bytes.byteLength < 41 || String.fromCharCode(...bytes.subarray(0, 4)) !== "TL01") return null;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const length = view.getUint32(37);
  if (bytes.byteLength !== 41 + length) return null;
  const hex = Array.from(bytes.subarray(4, 20), (value) => value.toString(16).padStart(2, "0")).join("");
  return {
    sessionId: `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`,
    epoch: view.getBigUint64(20),
    sequence: view.getBigUint64(28),
    kind: bytes[36]!,
    payload: bytes.slice(41),
  };
}

export function gridPayload(rows: number, cols: number): Uint8Array {
  const payload = new Uint8Array(4);
  new DataView(payload.buffer).setUint16(0, rows);
  new DataView(payload.buffer).setUint16(2, cols);
  return payload;
}

export class FakeTerminalSocket implements WatchSocket {
  binaryType = "blob";
  closed = false;
  /** Every message the client sent, raw. */
  readonly sent: (string | Uint8Array)[] = [];
  onClientMessage: (data: string | Uint8Array) => void = () => undefined;
  readonly #listeners = new Map<string, { listener: (event: any) => void; once: boolean }[]>();

  constructor(readonly url: string) {}

  addEventListener(type: "open" | "message" | "error" | "close", listener: (event: any) => void, options?: { once?: boolean }): void {
    const list = this.#listeners.get(type) ?? [];
    list.push({ listener, once: options?.once === true });
    this.#listeners.set(type, list);
  }

  send(data: string | Uint8Array): void {
    if (this.closed) throw new Error("socket is closed");
    const copy = typeof data === "string" ? data : data.slice();
    this.sent.push(copy);
    queueMicrotask(() => this.onClientMessage(copy));
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    queueMicrotask(() => this.#fire("close", {}));
  }

  serverJson(message: unknown): void { if (!this.closed) this.#fire("message", { data: JSON.stringify(message) }); }
  /** Delivers binary as a browser does with binaryType "arraybuffer". */
  serverBinary(bytes: Uint8Array): void {
    if (this.closed) return;
    if (this.binaryType !== "arraybuffer") throw new Error("client did not ask for ArrayBuffer messages");
    this.#fire("message", { data: bytes.slice().buffer });
  }

  /** The client's frames after the token, decoded the Rust way. */
  frames(): ClientFrame[] {
    return this.sent.flatMap((data) => {
      if (typeof data === "string") return [];
      const frame = rustDecode(data);
      return frame ? [frame] : [];
    });
  }

  #fire(type: string, event: unknown): void {
    const list = this.#listeners.get(type) ?? [];
    this.#listeners.set(type, list.filter((entry) => !entry.once));
    for (const entry of list) entry.listener(event);
  }
}

export type SessionScript = Readonly<{
  /** Error text the daemon answers Attach with (no such session…). */
  attachError?: string;
  rows?: number;
  cols?: number;
  replay?: readonly Uint8Array[];
}>;

export class FakeTerminalServer {
  readonly sockets: FakeTerminalSocket[] = [];
  readonly sessions = new Map<string, SessionScript>();
  down = false;
  tokenRefused = false;

  constructor(readonly access: FakeAccessServer) {}

  readonly factory = (url: string): FakeTerminalSocket => {
    const socket = new FakeTerminalSocket(url);
    this.sockets.push(socket);
    queueMicrotask(() => {
      if (this.down || !url.endsWith("/terminal")) { socket.close(); return; }
      void this.#serve(socket);
    });
    return socket;
  };

  open(): FakeTerminalSocket[] { return this.sockets.filter((socket) => !socket.closed); }

  /** Live output to every socket attached to the Session. */
  output(sessionId: string, epoch: number, bytes: Uint8Array, kind: number = KINDS.Output): void {
    for (const socket of this.open()) socket.serverBinary(rustFrame(sessionId, epoch, 0, kind, bytes));
  }

  async #serve(socket: FakeTerminalSocket): Promise<void> {
    const nonce = base64UrlEncode(globalThis.crypto.getRandomValues(new Uint8Array(32)));
    const fingerprint = this.access.fingerprint;
    let stage: "auth" | "token" | "frames" = "auth";
    let queue = Promise.resolve();
    const fail = (code: string, message: string) => {
      socket.serverJson({ kind: "error", protocolVersion: ACCESS_PROTOCOL_IDENTITY, code, message });
      socket.close();
    };
    socket.onClientMessage = (data) => {
      queue = queue.then(async () => {
        if (socket.closed) return;
        if (stage === "auth") {
          const message = typeof data === "string" ? JSON.parse(data) as Record<string, unknown> : {};
          const device = this.access.devices.get(String(message["deviceId"]));
          if (message["kind"] !== "authenticate" || !device || device.revoked) { fail("unauthenticated", "device is unknown or revoked"); return; }
          const key = await subtle.importKey("raw", fromBase64Url(device.publicKey), { name: "Ed25519" }, false, ["verify"]);
          const transcript = new TextEncoder().encode(`tl-access-v1|${fingerprint}|terminal|${nonce}`);
          if (!await subtle.verify({ name: "Ed25519" }, key, fromBase64Url(String(message["signature"])), transcript)) { fail("unauthenticated", "device proof is invalid"); return; }
          stage = "token";
          socket.serverJson({ kind: "authenticated", protocolVersion: ACCESS_PROTOCOL_IDENTITY, deviceId: device.deviceId, scope: device.scope, connectionToken: TOKEN });
          return;
        }
        if (stage === "token") {
          const expected = `TL01${TOKEN}`;
          const ok = typeof data !== "string" && !this.tokenRefused && String.fromCharCode(...data) === expected;
          socket.serverBinary(new TextEncoder().encode(ok ? "TLOK" : "TLAUTH"));
          if (ok) stage = "frames"; else socket.close();
          return;
        }
        if (typeof data === "string") return;
        const frame = rustDecode(data);
        if (!frame || frame.kind !== KINDS.Attach) return;
        const epoch = Number(frame.epoch);
        const script = this.sessions.get(frame.sessionId);
        if (!script || script.attachError) {
          socket.serverBinary(rustFrame(frame.sessionId, epoch, Number(frame.sequence), KINDS.Error, new TextEncoder().encode(script?.attachError ?? "session not found")));
          return;
        }
        const ack = new Uint8Array(12);
        ack.set(new TextEncoder().encode("TLRA"));
        socket.serverBinary(rustFrame(frame.sessionId, epoch, Number(frame.sequence), KINDS.Ack, ack));
        // A viewer is never made resize owner (the daemon only claims for
        // full-scope devices); tell it so, as the daemon does.
        socket.serverBinary(rustFrame(frame.sessionId, epoch, 0, KINDS.ResizeOwnership, new Uint8Array([0])));
        socket.serverBinary(rustFrame(frame.sessionId, epoch, 0, KINDS.Resize, gridPayload(script.rows ?? 24, script.cols ?? 80)));
        for (const chunk of script.replay ?? []) socket.serverBinary(rustFrame(frame.sessionId, epoch, 0, KINDS.ReplayOutput, chunk));
      });
    };
    socket.serverJson({
      kind: "challenge",
      protocolVersion: ACCESS_PROTOCOL_IDENTITY,
      controlProtocolVersion: CONTRACT_IDENTITY,
      channel: "terminal",
      nonce,
      serverFingerprint: fingerprint,
    });
  }
}
