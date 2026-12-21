import type { AccessDeviceScope } from "@termloop/contract/current";
import { isDeviceId, isServerFingerprint } from "./access-protocol.js";

/** What this browser keeps after pairing. The private key stays a
    non-extractable CryptoKey; nothing here is a bearer secret on its own. */
export type DeviceCredential = Readonly<{
  privateKey: CryptoKey;
  publicKey: string;
  deviceId: string;
  /** The server this browser paired with. A later challenge from a server
      with another fingerprint is refused, never re-trusted silently. */
  serverFingerprint: string;
  /** The person's display name, as typed on the pairing screen. Kept in this
      browser only: the pairing message carries no name. */
  deviceName: string;
  /** The scope the server last reported for this device. */
  scope: AccessDeviceScope;
  pairedAtEpochMs: number;
}>;

export interface CredentialStore {
  load(): Promise<DeviceCredential | null>;
  save(credential: DeviceCredential): Promise<void>;
  clear(): Promise<void>;
}

const DATABASE = "termloop-teams";
const STORE = "device";
const KEY = "current";

function requestResult<T>(request: IDBRequest<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error ?? new Error("IndexedDB request failed"));
  });
}

function transactionDone(transaction: IDBTransaction): Promise<void> {
  return new Promise((resolve, reject) => {
    transaction.oncomplete = () => resolve();
    transaction.onabort = () => reject(transaction.error ?? new Error("IndexedDB transaction aborted"));
    transaction.onerror = () => reject(transaction.error ?? new Error("IndexedDB transaction failed"));
  });
}

function isCryptoKey(value: unknown): value is CryptoKey {
  return typeof CryptoKey !== "undefined" && value instanceof CryptoKey;
}

/** Accepts a stored record only when every field is what pairing wrote; a
    damaged record reads as "not paired". */
export function parseStoredCredential(value: unknown): DeviceCredential | null {
  if (typeof value !== "object" || value === null) return null;
  const stored = value as Record<string, unknown>;
  if (stored["version"] !== 1) return null;
  const { privateKey, publicKey, deviceId, serverFingerprint, deviceName, scope, pairedAtEpochMs } = stored;
  if (!isCryptoKey(privateKey) || privateKey.extractable) return null;
  if (typeof publicKey !== "string" || !isDeviceId(deviceId) || !isServerFingerprint(serverFingerprint)) return null;
  if (typeof deviceName !== "string" || (scope !== "full" && scope !== "readOnly") || typeof pairedAtEpochMs !== "number") return null;
  return { privateKey, publicKey, deviceId, serverFingerprint, deviceName, scope, pairedAtEpochMs };
}

/** The credential in IndexedDB (never localStorage: a CryptoKey cannot live
    there, and the device id belongs with its key). */
export function createIndexedDbCredentialStore(factory: IDBFactory | undefined): CredentialStore {
  let opened: Promise<IDBDatabase> | null = null;
  const database = () => {
    opened ??= new Promise<IDBDatabase>((resolve, reject) => {
      if (!factory) throw new Error("IndexedDB is not available");
      const request = factory.open(DATABASE, 1);
      request.onupgradeneeded = () => {
        if (!request.result.objectStoreNames.contains(STORE)) request.result.createObjectStore(STORE);
      };
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error ?? new Error("IndexedDB could not be opened"));
      request.onblocked = () => reject(new Error("IndexedDB is blocked by another tab"));
    }).catch((error: unknown) => {
      opened = null;
      throw error;
    });
    return opened;
  };
  return {
    async load() {
      const db = await database();
      const value = await requestResult(db.transaction(STORE, "readonly").objectStore(STORE).get(KEY));
      return parseStoredCredential(value);
    },
    async save(credential) {
      const db = await database();
      const transaction = db.transaction(STORE, "readwrite");
      transaction.objectStore(STORE).put({ version: 1, ...credential }, KEY);
      await transactionDone(transaction);
    },
    async clear() {
      const db = await database();
      const transaction = db.transaction(STORE, "readwrite");
      transaction.objectStore(STORE).delete(KEY);
      await transactionDone(transaction);
    },
  };
}

/** An in-memory store, for tests. */
export function createMemoryCredentialStore(initial: DeviceCredential | null = null): CredentialStore & { readonly current: DeviceCredential | null } {
  let current = initial;
  return {
    get current() { return current; },
    async load() { return current; },
    async save(credential) { current = credential; },
    async clear() { current = null; },
  };
}
