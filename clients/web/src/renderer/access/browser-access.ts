import type { AccessDeviceScope, SocketFactory } from "@termloop/contract/current";
import type { TeamsTransport } from "../transport/teams-transport.js";
import { createDaemonTransport } from "../transport/daemon/daemon-transport.js";
import { AccessFailure, openControlConnection, pairWithCode, type AccessEndpoints } from "./access-connection.js";
import { normalizeDeviceName, normalizePairingCode } from "./access-protocol.js";
import type { CredentialStore, DeviceCredential } from "./credential-store.js";
import { browserProblem, generateDeviceKey, signWithDeviceKey, type BrowserEnvironment, type BrowserProblem } from "./device-key.js";

/** Everything the daemon dashboard needs to sign this browser in, behind one
    seam so the screens can be tested without a browser or a daemon. */
export interface BrowserAccess {
  problem(): Promise<BrowserProblem | null>;
  loadCredential(): Promise<DeviceCredential | null>;
  /** Makes a fresh device key, pairs it with the code, and saves the
      credential. Nothing is saved when pairing fails. */
  pair(input: Readonly<{ deviceName: string; pairingCode: string }>): Promise<DeviceCredential>;
  /** Deletes the key and device id from this browser. It cannot revoke the
      device on the server. */
  forget(): Promise<void>;
  transport(credential: DeviceCredential, callbacks: Readonly<{
    onScope: (scope: AccessDeviceScope) => void;
    onAccessProblem: (failure: AccessFailure) => void;
  }>): TeamsTransport;
}

export function createBrowserAccess(options: Readonly<{
  environment: BrowserEnvironment;
  store: CredentialStore;
  socketFactory: SocketFactory;
  endpoints: AccessEndpoints;
  now?: () => number;
}>): BrowserAccess {
  const now = options.now ?? Date.now;
  const subtle = () => {
    if (!options.environment.subtle) throw new AccessFailure("protocol", "This browser has no WebCrypto.");
    return options.environment.subtle;
  };
  return {
    problem: () => browserProblem(options.environment),
    loadCredential: () => options.store.load(),
    async pair(input) {
      const deviceName = normalizeDeviceName(input.deviceName);
      if (!deviceName) throw new AccessFailure("invalidInput", "Enter your name (1 to 80 characters).");
      const pairingCode = normalizePairingCode(input.pairingCode);
      if (!pairingCode) throw new AccessFailure("invalidInput", "A pairing code is 8 letters and digits, like ABCD-EF23.");
      const key = await generateDeviceKey(subtle());
      const paired = await pairWithCode({ socketFactory: options.socketFactory, url: options.endpoints.pairUrl, pairingCode, publicKey: key.publicKey });
      const credential: DeviceCredential = {
        privateKey: key.privateKey,
        publicKey: key.publicKey,
        deviceId: paired.deviceId,
        serverFingerprint: paired.serverFingerprint,
        deviceName,
        scope: paired.scope,
        pairedAtEpochMs: now(),
      };
      await options.store.save(credential);
      return credential;
    },
    forget: () => options.store.clear(),
    transport(credential, callbacks) {
      let current = credential;
      return createDaemonTransport({
        connect: () => openControlConnection({
          socketFactory: options.socketFactory,
          url: options.endpoints.controlUrl,
          deviceId: current.deviceId,
          serverFingerprint: current.serverFingerprint,
          sign: (transcript) => signWithDeviceKey(subtle(), current.privateKey, transcript),
        }),
        onAuthenticated: (scope) => {
          if (scope !== current.scope) {
            current = { ...current, scope };
            void options.store.save(current).catch(() => undefined);
          }
          callbacks.onScope(scope);
        },
        onAccessProblem: callbacks.onAccessProblem,
      });
    },
  };
}
