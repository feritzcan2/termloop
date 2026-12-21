import {
  ACCESS_PROTOCOL_IDENTITY,
  type AccessAuthenticated,
  type AccessChallenge,
  type AccessChannel,
  type AccessDeviceScope,
  type AccessPairChallenge,
  type AccessPaired,
  type AccessProtocolError,
} from "@termloop/contract/current";

/** Pure pieces of the device access protocol (contract/schema/access.v1):
    the proof transcript, base64url, pairing-code shape and guards for the
    server's handshake messages. The message types are the generated ones;
    the guards only check what the dashboard relies on before trusting a
    message, mirroring the schema patterns. */

/** `x-access-proof-transcript` in access.v1.schema.json. */
export function accessProofTranscript(serverFingerprint: string, channel: AccessChannel, nonce: string): string {
  return `tl-access-v1|${serverFingerprint}|${channel}|${nonce}`;
}

export function base64UrlEncode(bytes: Uint8Array): string {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

const PAIRING_CODE = /^[A-Z2-9]{4}-[A-Z2-9]{4}$/;
const FINGERPRINT = /^sha256:[0-9a-f]{64}$/;
const DEVICE_ID = /^[0-9a-f]{32}$/;
const NONCE = /^[A-Za-z0-9_-]{43}$/;
const CONNECTION_TOKEN = /^[0-9a-f]{64}$/;

/** Accepts what a person types (lower case, spaces, missing dash) and returns
    the canonical `XXXX-XXXX`, or null when it cannot be a pairing code. */
export function normalizePairingCode(input: string): string | null {
  const compact = input.toUpperCase().replace(/[\s-]/g, "");
  if (compact.length !== 8) return null;
  const code = `${compact.slice(0, 4)}-${compact.slice(4)}`;
  return PAIRING_CODE.test(code) ? code : null;
}

/** The person's display name as this browser keeps it: trimmed, one line,
    1 to 80 characters (the schema's device-name bounds). */
export function normalizeDeviceName(input: string): string | null {
  const name = input.replace(/[\u0000-\u001f\u007f\u202a-\u202e\u2066-\u2069]/g, "").replace(/\s+/g, " ").trim();
  const length = [...name].length;
  return length >= 1 && length <= 80 ? name : null;
}

export function isServerFingerprint(value: unknown): value is string {
  return typeof value === "string" && FINGERPRINT.test(value);
}

export function isDeviceId(value: unknown): value is string {
  return typeof value === "string" && DEVICE_ID.test(value);
}

function record(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value) ? value as Record<string, unknown> : null;
}

function isScope(value: unknown): value is AccessDeviceScope {
  return value === "full" || value === "readOnly";
}

function sameProtocol(message: Record<string, unknown>): boolean {
  return message["protocolVersion"] === ACCESS_PROTOCOL_IDENTITY;
}

export function asAccessError(value: unknown): AccessProtocolError | null {
  const message = record(value);
  if (!message || message["kind"] !== "error" || typeof message["code"] !== "string" || typeof message["message"] !== "string") return null;
  return message as unknown as AccessProtocolError;
}

export function asPairChallenge(value: unknown): AccessPairChallenge | null {
  const message = record(value);
  if (!message || message["kind"] !== "pairChallenge" || !sameProtocol(message) || !isServerFingerprint(message["serverFingerprint"])) return null;
  return message as unknown as AccessPairChallenge;
}

export function asPaired(value: unknown): AccessPaired | null {
  const message = record(value);
  if (!message || message["kind"] !== "paired" || !sameProtocol(message)) return null;
  if (!isDeviceId(message["deviceId"]) || !isScope(message["scope"]) || !isServerFingerprint(message["serverFingerprint"])) return null;
  return message as unknown as AccessPaired;
}

/** A challenge carries `protocolVersion` (the access protocol) and
    `controlProtocolVersion` (the control contract); callers compare the
    latter themselves so they can report a version mismatch. */
export function asChallenge(value: unknown): AccessChallenge | null {
  const message = record(value);
  if (!message || message["kind"] !== "challenge" || !sameProtocol(message)) return null;
  if (message["channel"] !== "control" || typeof message["nonce"] !== "string" || !NONCE.test(message["nonce"])) return null;
  if (!isServerFingerprint(message["serverFingerprint"]) || typeof message["controlProtocolVersion"] !== "string") return null;
  return message as unknown as AccessChallenge;
}

export function asAuthenticated(value: unknown, deviceId: string): AccessAuthenticated | null {
  const message = record(value);
  if (!message || message["kind"] !== "authenticated" || !sameProtocol(message) || message["deviceId"] !== deviceId) return null;
  if (!isScope(message["scope"]) || typeof message["connectionToken"] !== "string" || !CONNECTION_TOKEN.test(message["connectionToken"])) return null;
  return message as unknown as AccessAuthenticated;
}

/** How the dashboard names a device scope. */
export type AccessRole = "viewer" | "admin";

export function roleOfScope(scope: AccessDeviceScope): AccessRole {
  return scope === "full" ? "admin" : "viewer";
}
