import type { AccessDeviceScope, SocketFactory } from "@termloop/contract/current";
import type { TeamsTransport } from "../transport/teams-transport.js";
import { createTerminalViewers } from "../terminal/terminal-viewer.js";
import type { TerminalViewerPort } from "../terminal-watch.js";
import { createDaemonTransport } from "../transport/daemon/daemon-transport.js";
import { createDaemonTerminalSource } from "../transport/terminal/daemon-terminal-source.js";
import { openTerminalWatch, type WatchSocketFactory } from "../transport/terminal/watch-connection.js";
import { AccessFailure, openControlConnection, pairWithCode, type AccessEndpoints } from "./access-connection.js";
import { normalizePairingCode } from "./access-protocol.js";
import type { CredentialStore, DeviceCredential } from "./credential-store.js";
import { browserProblem, generateDeviceKey, signWithDeviceKey, type BrowserEnvironment, type BrowserProblem } from "./device-key.js";

/** Everything the daemon dashboard needs to sign this browser in, behind one
    seam so the screens can be tested without a browser or a daemon. */
export interface BrowserAccess {
  problem(): Promise<BrowserProblem | null>;
  loadCredential(): Promise<DeviceCredential | null>;
  /** Makes a fresh device key, pairs it with the code, and saves the
      credential. Nothing is saved when pairing fails. */
  pair(input: Readonly<{ pairingCode: string }>): Promise<DeviceCredential>;
  /** Deletes the key and device id from this browser. It cannot revoke the
      device on the server. */
  forget(): Promise<void>;
  transport(credential: DeviceCredential, callbacks: Readonly<{
    onScope: (scope: AccessDeviceScope) => void;
    onAccessProblem: (failure: AccessFailure) => void;
  }>): TeamsTransport;
  /** Watch-only terminals for this credential, over `/terminal`. Absent
      when no terminal socket factory was given. */
  terminals?(credential: DeviceCredential, callbacks: Readonly<{
    onAccessProblem: (failure: AccessFailure) => void;
  }>): TerminalViewerPort;
}

export function createBrowserAccess(options: Readonly<{
  environment: BrowserEnvironment;
  store: CredentialStore;
  socketFactory: SocketFactory;
  /** Binary-capable sockets for `/terminal`; without one there are no
      terminal views. */
  terminalSocketFactory?: WatchSocketFactory;
  endpoints: AccessEndpoints;
  now?: () => number;
}>): BrowserAccess {
  const now = options.now ?? Date.now;
  const subtle = () => {
    if (!options.environment.subtle) throw new AccessFailure("protocol", "This browser has no WebCrypto.");
    return options.environment.subtle;
  };
  const terminalSocketFactory = options.terminalSocketFactory;
  return {
    ...(terminalSocketFactory ? {
      terminals(credential: DeviceCredential, callbacks: Readonly<{ onAccessProblem: (failure: AccessFailure) => void }>): TerminalViewerPort {
        return createTerminalViewers(createDaemonTerminalSource({
          open: (target, onFrame) => openTerminalWatch({
            socketFactory: terminalSocketFactory,
            url: options.endpoints.terminalUrl,
            deviceId: credential.deviceId,
            serverFingerprint: credential.serverFingerprint,
            sign: (transcript) => signWithDeviceKey(subtle(), credential.privateKey, transcript),
            sessionId: target.sessionId,
            epoch: target.epoch,
            onFrame,
          }),
          onAccessProblem: callbacks.onAccessProblem,
        }));
      },
    } : {}),
    problem: () => browserProblem(options.environment),
    loadCredential: () => options.store.load(),
    async pair(input) {
      const pairingCode = normalizePairingCode(input.pairingCode);
      if (!pairingCode) throw new AccessFailure("invalidInput", "A pairing code is 8 letters and digits, like ABCD-EF23.");
      const key = await generateDeviceKey(subtle());
      const paired = await pairWithCode({ socketFactory: options.socketFactory, url: options.endpoints.pairUrl, pairingCode, publicKey: key.publicKey });
      const credential: DeviceCredential = {
        privateKey: key.privateKey,
        publicKey: key.publicKey,
        deviceId: paired.deviceId,
        serverFingerprint: paired.serverFingerprint,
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
