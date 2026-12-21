import { base64UrlEncode } from "./access-protocol.js";

/** This browser's device key: an Ed25519 key pair made by WebCrypto with a
    NON-extractable private key. The private key never leaves the CryptoKey
    object: it is not exported, logged, or put in a URL; it is only kept in
    IndexedDB (structured clone keeps it non-extractable) and used to sign
    access proofs. */
export type DeviceKey = Readonly<{
  privateKey: CryptoKey;
  /** The raw 32-byte public key, base64url (43 characters), as the server
      expects it in `pairExchange.publicKey`. */
  publicKey: string;
}>;

const ED25519 = { name: "Ed25519" } as const;

export async function generateDeviceKey(subtle: SubtleCrypto): Promise<DeviceKey> {
  const pair = await subtle.generateKey(ED25519, false, ["sign", "verify"]) as CryptoKeyPair;
  if (pair.privateKey.extractable) throw new Error("the browser made an extractable device key");
  const raw = new Uint8Array(await subtle.exportKey("raw", pair.publicKey));
  if (raw.byteLength !== 32) throw new Error("the browser made an unexpected public key");
  return { privateKey: pair.privateKey, publicKey: base64UrlEncode(raw) };
}

/** Signs one proof transcript; returns the 64-byte signature, base64url. */
export async function signWithDeviceKey(subtle: SubtleCrypto, privateKey: CryptoKey, transcript: string): Promise<string> {
  const signature = new Uint8Array(await subtle.sign(ED25519, privateKey, new TextEncoder().encode(transcript)));
  return base64UrlEncode(signature);
}

/** Why this browser cannot hold a device key, or null when it can. */
export type BrowserProblem = "insecureContext" | "noWebCrypto" | "noEd25519" | "noIndexedDb";

export type BrowserEnvironment = Readonly<{
  isSecureContext: boolean;
  subtle: SubtleCrypto | undefined;
  hasIndexedDb: boolean;
}>;

export function currentBrowserEnvironment(): BrowserEnvironment {
  return {
    isSecureContext: globalThis.isSecureContext === true,
    subtle: globalThis.crypto?.subtle,
    hasIndexedDb: typeof globalThis.indexedDB !== "undefined",
  };
}

/** Checks the environment once at start. Ed25519 support is probed by making
    a throwaway non-extractable key: feature detection by name is unreliable
    across engines. */
export async function browserProblem(environment: BrowserEnvironment): Promise<BrowserProblem | null> {
  if (!environment.isSecureContext) return "insecureContext";
  if (!environment.subtle) return "noWebCrypto";
  try {
    await environment.subtle.generateKey(ED25519, false, ["sign", "verify"]);
  } catch {
    return "noEd25519";
  }
  return environment.hasIndexedDb ? null : "noIndexedDb";
}
