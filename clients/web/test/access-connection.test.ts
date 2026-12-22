import { ACCESS_PROTOCOL_IDENTITY, CONTRACT_IDENTITY } from "@termloop/contract/current";
import { beforeEach, describe, expect, it } from "vitest";
import { AccessFailure, openControlConnection, sameOriginEndpoints } from "../src/renderer/access/access-connection.js";
import { createBrowserAccess, type BrowserAccess } from "../src/renderer/access/browser-access.js";
import { createMemoryCredentialStore, type DeviceCredential } from "../src/renderer/access/credential-store.js";
import { signWithDeviceKey } from "../src/renderer/access/device-key.js";
import { accessProblemOutcome } from "../src/renderer/ui/DaemonRoot.js";
import { ControlFailure, FakeAccessServer, settle } from "./fake-access-server.js";

const subtle = globalThis.crypto.subtle;
const ENDPOINTS = sameOriginEndpoints({ protocol: "https:", host: "teams.example.com" });

function setup() {
  const server = new FakeAccessServer();
  const store = createMemoryCredentialStore();
  const access = createBrowserAccess({
    environment: { isSecureContext: true, subtle, hasIndexedDb: true },
    store,
    socketFactory: server.factory,
    endpoints: ENDPOINTS,
    now: () => 1_000,
  });
  return { server, store, access };
}

async function failure(promise: Promise<unknown>): Promise<AccessFailure> {
  try {
    await promise;
  } catch (error) {
    if (error instanceof AccessFailure) return error;
    throw error;
  }
  throw new Error("expected an access failure");
}

function connect(server: FakeAccessServer, credential: DeviceCredential) {
  return openControlConnection({
    socketFactory: server.factory,
    url: ENDPOINTS.controlUrl,
    deviceId: credential.deviceId,
    serverFingerprint: credential.serverFingerprint,
    sign: (transcript) => signWithDeviceKey(subtle, credential.privateKey, transcript),
  });
}

describe("same-origin endpoints", () => {
  it("uses wss on an https page and ws on http", () => {
    expect(ENDPOINTS).toEqual({ pairUrl: "wss://teams.example.com/pair", controlUrl: "wss://teams.example.com/control", terminalUrl: "wss://teams.example.com/terminal" });
    expect(sameOriginEndpoints({ protocol: "http:", host: "127.0.0.1:5173" }).controlUrl).toBe("ws://127.0.0.1:5173/control");
  });
});

describe("pairing", () => {
  let server: FakeAccessServer;
  let store: ReturnType<typeof createMemoryCredentialStore>;
  let access: BrowserAccess;
  beforeEach(() => ({ server, store, access } = setup()));

  it("pairs with a valid code and keeps a non-extractable key, device id and fingerprint", async () => {
    server.issueCode("ABCD-EF23", "readOnly");
    const credential = await access.pair({ pairingCode: "abcd ef23" });
    expect(credential.deviceId).toMatch(/^[0-9a-f]{32}$/);
    expect(credential.serverFingerprint).toBe(server.fingerprint);
    expect(credential.scope).toBe("readOnly");
    expect("deviceName" in credential).toBe(false);
    expect(credential.privateKey.extractable).toBe(false);
    expect(store.current).toBe(credential);
    const exchange = server.sockets[0]!.received[0]!;
    expect(exchange).toEqual({
      kind: "pairExchange",
      protocolVersion: ACCESS_PROTOCOL_IDENTITY,
      pairingCode: "ABCD-EF23",
      publicKey: credential.publicKey,
      serverFingerprint: server.fingerprint,
    });
    // The device name is not part of the pairing message (the schema has no
    // field for it), and nothing secret is in the URL.
    expect(JSON.stringify(exchange)).not.toContain("Ada");
    expect(server.sockets[0]!.url).toBe("wss://teams.example.com/pair");
    expect(server.sockets[0]!.closed).toBe(true);
  });

  it("explains a wrong or used code and saves nothing", async () => {
    server.issueCode("ABCD-EF23");
    const wrong = await failure(access.pair({ pairingCode: "ZZZZ-ZZZZ" }));
    expect(wrong.kind).toBe("pairingDenied");
    expect(wrong.message).toMatch(/wrong, already used, or expired/);
    expect(wrong.retryable).toBe(false);
    expect(store.current).toBeNull();
    await access.pair({ pairingCode: "ABCD-EF23" });
    await store.clear();
    expect((await failure(access.pair({ pairingCode: "ABCD-EF23" }))).kind).toBe("pairingDenied");
    expect(store.current).toBeNull();
  });

  it("explains an expired code", async () => {
    server.codes.set("ABCD-EF23", { scope: "readOnly", expired: true });
    expect((await failure(access.pair({ pairingCode: "ABCD-EF23" }))).kind).toBe("pairingDenied");
  });

  it("tells apart the server's attempt limit", async () => {
    server.issueCode("ABCD-EF23");
    server.pairingRateLimited = true;
    const limited = await failure(access.pair({ pairingCode: "ABCD-EF23" }));
    expect(limited.kind).toBe("pairingLimited");
    expect(limited.message).toMatch(/Wait a minute/);
  });

  it("rejects malformed input before contacting the server", async () => {
    expect((await failure(access.pair({ pairingCode: "ABC" }))).kind).toBe("invalidInput");
    expect(server.sockets).toHaveLength(0);
  });

  it("refuses a paired answer for another fingerprint than the challenge's", async () => {
    server.issueCode("ABCD-EF23");
    server.pairedFingerprint = `sha256:${"cd".repeat(32)}`;
    expect((await failure(access.pair({ pairingCode: "ABCD-EF23" }))).kind).toBe("fingerprintChanged");
    expect(store.current).toBeNull();
  });

  it("reports an unreachable server as retryable", async () => {
    server.down = true;
    const down = await failure(access.pair({ pairingCode: "ABCD-EF23" }));
    expect(down.kind).toBe("unreachable");
    expect(down.retryable).toBe(true);
  });
});

describe("signing in on later visits", () => {
  it("authenticates silently with the stored key and reports the scope", async () => {
    const { server, access } = setup();
    server.issueCode("ABCD-EF23", "readOnly");
    const credential = await access.pair({ pairingCode: "ABCD-EF23" });
    // A later visit: only the stored credential, no code, no prompt.
    const stored = await access.loadCredential();
    expect(stored).toBe(credential);
    const connection = await connect(server, stored!);
    expect(connection.scope).toBe("readOnly");
    const control = server.openControlSockets()[0]!;
    expect(control.received[0]).toMatchObject({ kind: "authenticate", protocolVersion: ACCESS_PROTOCOL_IDENTITY, deviceId: credential.deviceId });
    expect(String(control.received[0]!["signature"])).toMatch(/^[A-Za-z0-9_-]{86}$/);
    server.handle("project.list", () => []);
    expect(await connection.call("project.list", {})).toEqual([]);
    expect(control.received[1]).toMatchObject({ protocolVersion: CONTRACT_IDENTITY, token: "c".repeat(64), method: "project.list" });
    connection.close();
  });

  it("treats a revoked device as a rejected credential", async () => {
    const { server, access } = setup();
    server.issueCode("ABCD-EF23");
    const credential = await access.pair({ pairingCode: "ABCD-EF23" });
    server.revoke(credential.deviceId);
    const revoked = await failure(connect(server, credential));
    expect(revoked.kind).toBe("credentialRejected");
    expect(accessProblemOutcome(revoked)).toBe("forgetAndPair");
  });

  it("refuses a server whose fingerprint changed, without signing anything", async () => {
    const { server, access } = setup();
    server.issueCode("ABCD-EF23");
    const credential = await access.pair({ pairingCode: "ABCD-EF23" });
    server.fingerprint = `sha256:${"ef".repeat(32)}`;
    const changed = await failure(connect(server, credential));
    expect(changed.kind).toBe("fingerprintChanged");
    expect(changed.retryable).toBe(false);
    expect(accessProblemOutcome(changed)).toBe("refuseServer");
    const control = server.sockets.at(-1)!;
    expect(control.received).toEqual([]);
    expect(control.closed).toBe(true);
  });

  it("refuses a server running another control contract", async () => {
    const { server, access } = setup();
    server.issueCode("ABCD-EF23");
    const credential = await access.pair({ pairingCode: "ABCD-EF23" });
    server.controlProtocolVersion = `sha256:${"0".repeat(64)}`;
    const mismatch = await failure(connect(server, credential));
    expect(mismatch.kind).toBe("versionMismatch");
    expect(accessProblemOutcome(mismatch)).toBe("stay");
  });

  it("rejects pending calls when the connection drops and reports the close once", async () => {
    const { server, access } = setup();
    server.issueCode("ABCD-EF23");
    const credential = await access.pair({ pairingCode: "ABCD-EF23" });
    const connection = await connect(server, credential);
    const reasons: string[] = [];
    connection.onClose((reason) => reasons.push(reason));
    server.handle("project.list", () => new Promise(() => undefined));
    const pending = connection.call("project.list", {});
    await settle();
    server.dropAll();
    await expect(pending).rejects.toThrow(/closed/);
    await settle();
    expect(reasons).toHaveLength(1);
  });

  it("passes on which step a refused workflow fails at", async () => {
    const { server, access } = setup();
    server.issueCode("ABCD-EF23", "full");
    const connection = await connect(server, await access.pair({ pairingCode: "ABCD-EF23" }));
    const playbookExit = { problem: "unknownStep", milestoneId: "review", answer: "no" } as const;
    server.handle("playbook.get", () => new ControlFailure("invalidMessage", "refused", playbookExit));
    await expect(connection.call("playbook.get", { projectId: "p" })).rejects.toMatchObject({ code: "invalidMessage", playbookExit });
    connection.close();
  });

  it("rejects a result that does not match the generated contract", async () => {
    const { server, access } = setup();
    server.issueCode("ABCD-EF23");
    const credential = await access.pair({ pairingCode: "ABCD-EF23" });
    const connection = await connect(server, credential);
    server.handle("project.list", () => ({ not: "a list" }));
    await expect(connection.call("project.list", {})).rejects.toThrow(/invalid result/);
    connection.close();
  });
});

describe("signing out", () => {
  it("deletes the key and device id from this browser", async () => {
    const { server, store, access } = setup();
    server.issueCode("ABCD-EF23");
    await access.pair({ pairingCode: "ABCD-EF23" });
    await access.forget();
    expect(store.current).toBeNull();
    expect(await access.loadCredential()).toBeNull();
  });
});
