import { beforeEach, describe, expect, it } from "vitest";
import { AccessFailure, sameOriginEndpoints } from "../src/renderer/access/access-connection.js";
import { createBrowserAccess } from "../src/renderer/access/browser-access.js";
import { createMemoryCredentialStore, type DeviceCredential } from "../src/renderer/access/credential-store.js";
import { signWithDeviceKey } from "../src/renderer/access/device-key.js";
import type { WatchEvent, WatchStatus } from "../src/renderer/transport/terminal-source.js";
import { createDaemonTerminalSource, type PageVisibility } from "../src/renderer/transport/terminal/daemon-terminal-source.js";
import { openTerminalWatch, type WatchFrameEvent } from "../src/renderer/transport/terminal/watch-connection.js";
import * as frames from "../src/renderer/transport/terminal/watch-frames.js";
import { FakeAccessServer, ManualTimers, settle } from "./fake-access-server.js";
import { FakeTerminalServer, KINDS, rustDecode, rustFrame, type FakeTerminalSocket } from "./fake-terminal-server.js";

const subtle = globalThis.crypto.subtle;
const ENDPOINTS = sameOriginEndpoints({ protocol: "https:", host: "teams.example.com" });
const SESSION = "0f1e2d3c-4b5a-4968-8776-655443322110";
const EPOCH = 7;
const encode = (text: string) => new TextEncoder().encode(text);

describe("watch frames match the daemon's terminal-wire layout", () => {
  it("encodes Attach byte for byte as the Rust encoder lays it out, with the watch replay request", () => {
    const attach = frames.encodeWatchFrame(frames.KIND_ATTACH, SESSION, EPOCH, 3);
    const request = new Uint8Array(12);
    request.set(encode("TLRQ"));
    new DataView(request.buffer).setUint32(4, 1024 * 1024);
    new DataView(request.buffer).setUint32(8, 0x40000000 | 64 * 1024);
    expect([...attach]).toEqual([...rustFrame(SESSION, EPOCH, 3, 10, request)]);
    // Golden header bytes, written out.
    expect([...attach.subarray(0, 41)]).toEqual([
      0x54, 0x4c, 0x30, 0x31,
      0x0f, 0x1e, 0x2d, 0x3c, 0x4b, 0x5a, 0x49, 0x68, 0x87, 0x76, 0x65, 0x54, 0x43, 0x32, 0x21, 0x10,
      0, 0, 0, 0, 0, 0, 0, 7,
      0, 0, 0, 0, 0, 0, 0, 3,
      10,
      0, 0, 0, 12,
    ]);
    // Neither the mouse-modes bit nor any unknown bit is requested.
    expect(new DataView(attach.buffer).getUint32(41 + 8) & 0x80000000).toBe(0);
  });

  it("encodes Detach with an empty payload", () => {
    expect([...frames.encodeWatchFrame(frames.KIND_DETACH, SESSION, EPOCH, 4)]).toEqual([...rustFrame(SESSION, EPOCH, 4, 15)]);
  });

  it("cannot encode any frame kind other than Attach and Detach", () => {
    expect(frames.WATCH_CLIENT_KINDS).toEqual([KINDS.Attach, KINDS.Detach]);
    expect(Object.isFrozen(frames.WATCH_CLIENT_KINDS)).toBe(true);
    for (let kind = 0; kind <= 255; kind += 1) {
      if (kind === KINDS.Attach || kind === KINDS.Detach) continue;
      expect(() => frames.encodeWatchFrame(kind, SESSION, EPOCH, 1)).toThrow();
    }
    // The module exports no other encoder.
    const encoders = Object.entries(frames).filter(([name, value]) => typeof value === "function" && /^encode/.test(name)).map(([name]) => name).sort();
    expect(encoders).toEqual(["encodeTerminalToken", "encodeWatchFrame"]);
  });

  it("decodes server frames and refuses malformed ones", () => {
    const output = frames.decodeServerFrame(rustFrame(SESSION, EPOCH, 9, KINDS.Output, encode("hi")))!;
    expect(output).toMatchObject({ sessionId: SESSION, epoch: EPOCH, sequence: 9n, kind: KINDS.Output });
    expect(new TextDecoder().decode(output.payload)).toBe("hi");
    const valid = rustFrame(SESSION, EPOCH, 9, KINDS.Output, encode("hi"));
    expect(frames.decodeServerFrame(valid.subarray(0, 40))).toBeNull();
    expect(frames.decodeServerFrame(valid.subarray(0, valid.length - 1))).toBeNull();
    const badMagic = valid.slice(); badMagic[0] = 0x58;
    expect(frames.decodeServerFrame(badMagic)).toBeNull();
    const huge = valid.slice(); new DataView(huge.buffer).setUint32(37, 0xffffffff);
    expect(frames.decodeServerFrame(huge)).toBeNull();
    expect(frames.decodeGrid(new Uint8Array([0, 30, 0, 120]))).toEqual({ rows: 30, cols: 120 });
    expect(frames.decodeGrid(new Uint8Array([0, 0, 0, 120]))).toBeNull();
  });

  it("encodes the token binding as the daemon expects and refuses anything else", () => {
    expect(new TextDecoder().decode(frames.encodeTerminalToken("a".repeat(64)))).toBe(`TL01${"a".repeat(64)}`);
    expect(() => frames.encodeTerminalToken("a".repeat(63))).toThrow();
    expect(() => frames.encodeTerminalToken(`${"a".repeat(63)}\n`)).toThrow();
  });
});

async function pairedSetup(scope: "readOnly" | "full" = "readOnly") {
  const access = new FakeAccessServer();
  const terminal = new FakeTerminalServer(access);
  const browser = createBrowserAccess({
    environment: { isSecureContext: true, subtle, hasIndexedDb: true },
    store: createMemoryCredentialStore(),
    socketFactory: access.factory,
    terminalSocketFactory: terminal.factory,
    endpoints: ENDPOINTS,
  });
  access.issueCode("ABCD-EF23", scope);
  const credential = await browser.pair({ pairingCode: "ABCD-EF23" });
  return { access, terminal, browser, credential };
}

function open(terminal: FakeTerminalServer, credential: DeviceCredential, onFrame: (event: WatchFrameEvent) => void, sessionId = SESSION) {
  return openTerminalWatch({
    socketFactory: terminal.factory,
    url: ENDPOINTS.terminalUrl,
    deviceId: credential.deviceId,
    serverFingerprint: credential.serverFingerprint,
    sign: (transcript) => signWithDeviceKey(subtle, credential.privateKey, transcript),
    sessionId,
    epoch: EPOCH,
    onFrame,
  });
}

/** Asserts every message the client wrote: one JSON authenticate, one
    token binding, then only Attach and Detach frames. */
function expectOnlyWatchTraffic(socket: FakeTerminalSocket): void {
  const [auth, token, ...rest] = socket.sent;
  expect(typeof auth).toBe("string");
  expect(Object.keys(JSON.parse(auth as string)).sort()).toEqual(["deviceId", "kind", "protocolVersion", "signature"]);
  expect(JSON.parse(auth as string).kind).toBe("authenticate");
  expect(token).toBeInstanceOf(Uint8Array);
  expect(new TextDecoder().decode(token as Uint8Array)).toMatch(/^TL01[0-9a-f]{64}$/);
  for (const data of rest) {
    expect(data).toBeInstanceOf(Uint8Array);
    const frame = rustDecode(data as Uint8Array)!;
    expect(frame).not.toBeNull();
    expect([KINDS.Attach, KINDS.Detach]).toContain(frame.kind);
    if (frame.kind === KINDS.Detach) expect(frame.payload.byteLength).toBe(0);
  }
}

describe("a watch connection", () => {
  let setup: Awaited<ReturnType<typeof pairedSetup>>;
  beforeEach(async () => { setup = await pairedSetup(); });

  it("signs in on the terminal channel, binds the token, attaches and streams replay then live output", async () => {
    const { terminal, credential } = setup;
    terminal.sessions.set(SESSION, { rows: 30, cols: 100, replay: [encode("replayed\r\n")] });
    const events: WatchFrameEvent[] = [];
    const watch = await open(terminal, credential, (event) => events.push(event));
    await settle();
    terminal.output(SESSION, EPOCH, encode("live"));
    // Frames for another Session or epoch are ignored.
    terminal.output("ffffffff-ffff-4fff-8fff-ffffffffffff", EPOCH, encode("other"));
    terminal.output(SESSION, EPOCH + 1, encode("old"));
    expect(events.map((event) => event.kind)).toEqual(["attached", "grid", "output", "output"]);
    expect(events[1]).toEqual({ kind: "grid", rows: 30, cols: 100 });
    expect(events.filter((event) => event.kind === "output").map((event) => new TextDecoder().decode((event as { bytes: Uint8Array }).bytes))).toEqual(["replayed\r\n", "live"]);
    const socket = terminal.sockets[0]!;
    expect(socket.binaryType).toBe("arraybuffer");
    watch.close();
    await settle();
    expect(socket.closed).toBe(true);
    expectOnlyWatchTraffic(socket);
    expect(socket.frames().map((frame) => frame.kind)).toEqual([KINDS.Attach, KINDS.Detach]);
  });

  it("refuses a challenge for another channel", async () => {
    const { terminal, credential, access } = setup;
    const original = terminal.factory;
    const lying = (url: string) => {
      const socket = original(url);
      const serverJson = socket.serverJson.bind(socket);
      socket.serverJson = (message) => serverJson({ ...(message as object), ...((message as { kind?: string }).kind === "challenge" ? { channel: "control" } : {}) });
      return socket;
    };
    await expect(openTerminalWatch({
      socketFactory: lying, url: ENDPOINTS.terminalUrl, deviceId: credential.deviceId, serverFingerprint: access.fingerprint,
      sign: (transcript) => signWithDeviceKey(subtle, credential.privateKey, transcript), sessionId: SESSION, epoch: EPOCH, onFrame: () => undefined,
    })).rejects.toMatchObject({ kind: "protocol" });
  });

  it("reports a missing Session as refused", async () => {
    const events: WatchFrameEvent[] = [];
    await open(setup.terminal, setup.credential, (event) => events.push(event));
    await settle();
    expect(events).toEqual([{ kind: "refused", message: "session not found" }]);
  });

  it("fails with credentialRejected for a revoked device", async () => {
    setup.access.revoke(setup.credential.deviceId);
    const error = await open(setup.terminal, setup.credential, () => undefined).catch((value: unknown) => value);
    expect(error).toBeInstanceOf(AccessFailure);
    expect((error as AccessFailure).kind).toBe("credentialRejected");
  });

  it("fails as a protocol error when the token is refused", async () => {
    setup.terminal.tokenRefused = true;
    const error = await open(setup.terminal, setup.credential, () => undefined).catch((value: unknown) => value);
    expect((error as AccessFailure).kind).toBe("protocol");
  });
});

class FakeVisibility implements PageVisibility {
  isHidden = false;
  readonly #listeners = new Set<() => void>();
  hidden() { return this.isHidden; }
  onChange(listener: () => void) { this.#listeners.add(listener); return () => this.#listeners.delete(listener); }
  set(hidden: boolean) { this.isHidden = hidden; for (const listener of this.#listeners) listener(); }
  get listeners() { return this.#listeners.size; }
}

describe("the daemon terminal source", () => {
  let setup: Awaited<ReturnType<typeof pairedSetup>>;
  let timers: ManualTimers;
  let visibility: FakeVisibility;
  let problems: AccessFailure[];

  beforeEach(async () => {
    setup = await pairedSetup();
    timers = new ManualTimers();
    visibility = new FakeVisibility();
    problems = [];
  });

  function source() {
    const { terminal, credential } = setup;
    return createDaemonTerminalSource({
      open: (target, onFrame) => open(terminal, credential, onFrame, target.sessionId),
      onAccessProblem: (failure) => problems.push(failure),
      visibility,
      setTimer: timers.setTimer,
      clearTimer: timers.clearTimer,
      random: () => 0.5,
    });
  }

  function record() {
    const events: WatchEvent[] = [];
    const statuses = () => events.filter((event): event is { kind: "status"; status: WatchStatus } => event.kind === "status").map((event) => event.status.kind);
    return { events, statuses, listener: (event: WatchEvent) => events.push(event) };
  }

  it("goes live with a reset, the grid and the replay; stop detaches and closes", async () => {
    setup.terminal.sessions.set(SESSION, { rows: 20, cols: 90, replay: [encode("hello")] });
    const { events, statuses, listener } = record();
    const stop = source().watch({ sessionId: SESSION, epoch: EPOCH }, listener);
    expect(events).toEqual([]); // nothing synchronous
    await timers.advance(0);
    expect(statuses()).toEqual(["connecting", "live"]);
    expect(events.map((event) => event.kind)).toEqual(["status", "reset", "status", "grid", "output"]);
    stop();
    await settle();
    const socket = setup.terminal.sockets[0]!;
    expect(socket.closed).toBe(true);
    expect(socket.frames().map((frame) => frame.kind)).toEqual([KINDS.Attach, KINDS.Detach]);
    expect(visibility.listeners).toBe(0);
  });

  it("reconnects with growing jittered backoff and replays from a reset", async () => {
    setup.terminal.sessions.set(SESSION, { replay: [encode("x")] });
    const { events, statuses, listener } = record();
    source().watch({ sessionId: SESSION, epoch: EPOCH }, listener);
    await timers.advance(0);
    setup.terminal.down = true;
    setup.terminal.sockets[0]!.close();
    await timers.advance(0);
    const delays = () => events.flatMap((event) => event.kind === "status" && event.status.kind === "reconnecting" ? [event.status.delayMs] : []);
    expect(delays()).toEqual([750]);
    await timers.advance(750);
    await timers.advance(1500);
    await timers.advance(3000);
    expect(delays()).toEqual([750, 1500, 3000, 6000]);
    for (let index = 0; index < 10; index += 1) await timers.advance(60_000);
    expect(Math.max(...delays())).toBe(22_500); // half to full of the 30 s cap, at random 0.5
    setup.terminal.down = false;
    await timers.advance(60_000);
    expect(statuses().at(-1)).toBe("live");
    expect(events.filter((event) => event.kind === "reset")).toHaveLength(2);
    expect(setup.terminal.open()).toHaveLength(1);
  });

  it("ends for good when the session ends, and never reconnects", async () => {
    setup.terminal.sessions.set(SESSION, {});
    const { statuses, listener } = record();
    source().watch({ sessionId: SESSION, epoch: EPOCH }, listener);
    await timers.advance(0);
    setup.terminal.output(SESSION, EPOCH, new Uint8Array(0), KINDS.Eof);
    await timers.advance(120_000);
    expect(statuses()).toEqual(["connecting", "live", "ended"]);
    expect(setup.terminal.sockets).toHaveLength(1);
    expect(setup.terminal.open()).toHaveLength(0);
  });

  it("reports a missing session as notFound without retrying", async () => {
    const { statuses, listener } = record();
    source().watch({ sessionId: SESSION, epoch: EPOCH }, listener);
    await timers.advance(120_000);
    expect(statuses()).toEqual(["connecting", "notFound"]);
    expect(setup.terminal.sockets).toHaveLength(1);
  });

  it("reports a refused capability as denied without retrying", async () => {
    setup.terminal.sessions.set(SESSION, { attachError: "credential does not allow terminal watching" });
    const { statuses, listener } = record();
    source().watch({ sessionId: SESSION, epoch: EPOCH }, listener);
    await timers.advance(120_000);
    expect(statuses()).toEqual(["connecting", "denied"]);
  });

  it("reports a revoked key, tells the sign-in gate, and stops", async () => {
    setup.terminal.sessions.set(SESSION, {});
    const { statuses, listener } = record();
    source().watch({ sessionId: SESSION, epoch: EPOCH }, listener);
    await timers.advance(0);
    setup.access.revoke(setup.credential.deviceId);
    for (const socket of setup.terminal.open()) socket.close(); // the daemon closes revoked sockets
    await timers.advance(120_000);
    expect(statuses()).toEqual(["connecting", "live", "reconnecting", "connecting", "revoked"]);
    expect(problems.map((problem) => problem.kind)).toEqual(["credentialRejected"]);
    expect(setup.terminal.open()).toHaveLength(0);
  });

  it("keeps one live watch: a second watch stops the first", async () => {
    const other = "11111111-2222-4333-8444-555555555555";
    setup.terminal.sessions.set(SESSION, {});
    setup.terminal.sessions.set(other, {});
    const first = record();
    const second = record();
    const watching = source();
    watching.watch({ sessionId: SESSION, epoch: EPOCH }, first.listener);
    await timers.advance(0);
    watching.watch({ sessionId: other, epoch: EPOCH }, second.listener);
    await timers.advance(0);
    expect(setup.terminal.open()).toHaveLength(1);
    expect(setup.terminal.open()[0]!.frames()[0]!.sessionId).toBe(other);
    expect(first.statuses()).toEqual(["connecting", "live"]);
    expect(second.statuses()).toEqual(["connecting", "live"]);
  });

  it("closes the socket after the page is hidden for the grace period and reattaches when shown", async () => {
    setup.terminal.sessions.set(SESSION, { replay: [encode("x")] });
    const { events, statuses, listener } = record();
    source().watch({ sessionId: SESSION, epoch: EPOCH }, listener);
    await timers.advance(0);
    visibility.set(true);
    await timers.advance(9_000);
    expect(setup.terminal.open()).toHaveLength(1); // a quick tab switch keeps it
    visibility.set(false);
    visibility.set(true);
    await timers.advance(10_000);
    expect(setup.terminal.open()).toHaveLength(0);
    expect(statuses().at(-1)).toBe("paused");
    await timers.advance(600_000);
    expect(setup.terminal.sockets).toHaveLength(1); // no reconnects while hidden
    visibility.set(false);
    await timers.advance(0);
    expect(statuses().slice(-2)).toEqual(["connecting", "live"]);
    expect(events.filter((event) => event.kind === "reset")).toHaveLength(2);
    expect(setup.terminal.sockets[0]!.frames().map((frame) => frame.kind)).toEqual([KINDS.Attach, KINDS.Detach]);
  });

  it("starts paused in a hidden tab and does not connect", async () => {
    visibility.isHidden = true;
    const { statuses, listener } = record();
    source().watch({ sessionId: SESSION, epoch: EPOCH }, listener);
    await timers.advance(60_000);
    expect(statuses()).toEqual(["paused"]);
    expect(setup.terminal.sockets).toHaveLength(0);
  });

  it("sends nothing but sign-in, the token, Attach and Detach across a whole hostile lifecycle", async () => {
    const hostile = [
      "\u001b[c", "\u001b[>c", "\u001b[6n", "\u001b[5n", "\u001b]11;?\u0007", "\u001b]52;c;?\u0007",
      "\u001b[?1000h\u001b[?1004h\u001b[?2004h", "\u001b[18t", "\u001bP$q\"p\u001b\\", "\u0005",
    ].map(encode);
    setup.terminal.sessions.set(SESSION, { replay: hostile });
    const watching = source();
    const stop = watching.watch({ sessionId: SESSION, epoch: EPOCH }, () => undefined);
    await timers.advance(0);
    for (const chunk of hostile) setup.terminal.output(SESSION, EPOCH, chunk);
    setup.terminal.sockets[0]!.close();
    await timers.advance(5_000);
    visibility.set(true);
    await timers.advance(10_000);
    visibility.set(false);
    await timers.advance(0);
    stop();
    await settle();
    expect(setup.terminal.sockets.length).toBeGreaterThanOrEqual(3);
    for (const socket of setup.terminal.sockets) expectOnlyWatchTraffic(socket);
  });
});

describe("browser access", () => {
  it("offers terminals only when it has a terminal socket factory", async () => {
    const { browser, credential } = await pairedSetup();
    expect(browser.terminals?.(credential, { onAccessProblem: () => undefined })).toBeDefined();
    const plain = createBrowserAccess({
      environment: { isSecureContext: true, subtle, hasIndexedDb: true },
      store: createMemoryCredentialStore(),
      socketFactory: new FakeAccessServer().factory,
      endpoints: ENDPOINTS,
    });
    expect(plain.terminals).toBeUndefined();
  });
});
