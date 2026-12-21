import { describe, expect, it } from "vitest";
import { accessProofTranscript, base64UrlEncode, normalizeDeviceName, normalizePairingCode, roleOfScope } from "../src/renderer/access/access-protocol.js";
import { browserProblem, generateDeviceKey, signWithDeviceKey } from "../src/renderer/access/device-key.js";
import { fromBase64Url } from "./fake-access-server.js";

const subtle = globalThis.crypto.subtle;

// The same inputs as the daemon's own proof test
// (modules/platform/src/access_crypto.rs): signing key bytes [7; 32], nonce
// bytes [9; 32], fingerprint "sha256:" + 64 × "a". Ed25519 is deterministic,
// so the signature below is a fixed vector (computed with node:crypto).
const SEED = new Uint8Array(32).fill(7);
const PKCS8_PREFIX = Uint8Array.from([0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20]);
const FINGERPRINT = `sha256:${"a".repeat(64)}`;
const NONCE = base64UrlEncode(new Uint8Array(32).fill(9));
const TRANSCRIPT = `tl-access-v1|${FINGERPRINT}|control|CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQk`;
const PUBLIC_KEY = "6kpsY-KcUgq-9VB7Ey7F-ZVHdq6-vnuSQh7qaRRG0iw";
const SIGNATURE = "AWzXM-J1V4nGGFpIxMpZZOYGdlzltl5dgdGA-672U6ed2x6ZbihA9kh18GkLBy0vi9eO28uvi7XI8m9eeXGjAQ";

describe("the access proof", () => {
  it("signs the schema's transcript format", () => {
    expect(NONCE).toBe("CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQk");
    expect(accessProofTranscript(FINGERPRINT, "control", NONCE)).toBe(TRANSCRIPT);
  });

  it("matches the fixed Ed25519 vector with a non-extractable WebCrypto key", async () => {
    const pkcs8 = new Uint8Array([...PKCS8_PREFIX, ...SEED]);
    const privateKey = await subtle.importKey("pkcs8", pkcs8, { name: "Ed25519" }, false, ["sign"]);
    expect(privateKey.extractable).toBe(false);
    const signature = await signWithDeviceKey(subtle, privateKey, accessProofTranscript(FINGERPRINT, "control", NONCE));
    expect(signature).toBe(SIGNATURE);
    expect(signature).toMatch(/^[A-Za-z0-9_-]{86}$/);
    const publicKey = await subtle.importKey("raw", fromBase64Url(PUBLIC_KEY), { name: "Ed25519" }, false, ["verify"]);
    expect(await subtle.verify({ name: "Ed25519" }, publicKey, fromBase64Url(signature), new TextEncoder().encode(TRANSCRIPT))).toBe(true);
    // Bound to the channel: the same proof does not verify for another one.
    const terminal = new TextEncoder().encode(accessProofTranscript(FINGERPRINT, "terminal", NONCE));
    expect(await subtle.verify({ name: "Ed25519" }, publicKey, fromBase64Url(signature), terminal)).toBe(false);
  });

  it("makes device keys whose private half cannot be exported", async () => {
    const key = await generateDeviceKey(subtle);
    expect(key.privateKey.extractable).toBe(false);
    expect(key.publicKey).toMatch(/^[A-Za-z0-9_-]{43}$/);
    await expect(subtle.exportKey("pkcs8", key.privateKey)).rejects.toThrow();
    await expect(subtle.exportKey("jwk", key.privateKey)).rejects.toThrow();
  });
});

describe("pairing input", () => {
  it("normalizes what people type into the schema's code shape", () => {
    expect(normalizePairingCode("abcd-ef23")).toBe("ABCD-EF23");
    expect(normalizePairingCode(" abcd ef23 ")).toBe("ABCD-EF23");
    expect(normalizePairingCode("ABCDEF23")).toBe("ABCD-EF23");
    expect(normalizePairingCode("ABCD-EF2")).toBeNull();
    expect(normalizePairingCode("ABCD-EF2311")).toBeNull();
    expect(normalizePairingCode("ABCD-EF01")).toBeNull();
    expect(normalizePairingCode("ABCD_EF23")).toBeNull();
  });

  it("keeps a one-line display name of 1 to 80 characters", () => {
    expect(normalizeDeviceName("  Ada   Lovelace ")).toBe("Ada Lovelace");
    expect(normalizeDeviceName("Ada\u202E\nLovelace")).toBe("AdaLovelace");
    expect(normalizeDeviceName("   ")).toBeNull();
    expect(normalizeDeviceName("x".repeat(81))).toBeNull();
    expect(normalizeDeviceName("x".repeat(80))).toBe("x".repeat(80));
  });

  it("names scopes as roles", () => {
    expect(roleOfScope("readOnly")).toBe("viewer");
    expect(roleOfScope("full")).toBe("admin");
  });
});

describe("browser support", () => {
  it("refuses an insecure context before touching crypto", async () => {
    expect(await browserProblem({ isSecureContext: false, subtle, hasIndexedDb: true })).toBe("insecureContext");
  });

  it("reports missing WebCrypto, missing Ed25519 and missing IndexedDB", async () => {
    expect(await browserProblem({ isSecureContext: true, subtle: undefined, hasIndexedDb: true })).toBe("noWebCrypto");
    const noEd25519 = { generateKey: () => Promise.reject(new DOMException("Unrecognized name", "NotSupportedError")) } as unknown as SubtleCrypto;
    expect(await browserProblem({ isSecureContext: true, subtle: noEd25519, hasIndexedDb: true })).toBe("noEd25519");
    expect(await browserProblem({ isSecureContext: true, subtle, hasIndexedDb: false })).toBe("noIndexedDb");
    expect(await browserProblem({ isSecureContext: true, subtle, hasIndexedDb: true })).toBeNull();
  });
});
