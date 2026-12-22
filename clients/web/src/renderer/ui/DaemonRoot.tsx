import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { AccessDeviceScope } from "@termloop/contract/current";
import { AccessFailure } from "../access/access-connection.js";
import { roleOfScope } from "../access/access-protocol.js";
import type { BrowserAccess } from "../access/browser-access.js";
import type { DeviceCredential } from "../access/credential-store.js";
import type { BrowserProblem } from "../access/device-key.js";
import type { PendingGitHubReturn } from "../state/github-app.js";
import { ProjectionStore } from "../state/projection-store.js";
import { App } from "./App.js";
import { BrowserProblemScreen, CheckingScreen, FingerprintChangedScreen, PairingScreen, StorageProblemScreen } from "./AccessScreens.js";

export type GateState =
  | Readonly<{ kind: "checking" }>
  | Readonly<{ kind: "browserProblem"; problem: BrowserProblem }>
  | Readonly<{ kind: "storageProblem" }>
  | Readonly<{ kind: "pairing"; notice: string | null }>
  | Readonly<{ kind: "signedIn"; credential: DeviceCredential }>
  | Readonly<{ kind: "fingerprintChanged"; credential: DeviceCredential }>;

/** What the gate does when the signed-in transport hits a failure a person
    must resolve:
    - the server rejects the key (revoked or removed device): delete the stale
      key and device id, and go back to pairing;
    - the server's fingerprint changed: refuse it and explain, keeping the key
      until the person explicitly chooses to forget the old server;
    - anything else (a version mismatch): stay on the dashboard, which shows
      the transport's message and asks for a reload. */
export function accessProblemOutcome(failure: AccessFailure): "forgetAndPair" | "refuseServer" | "stay" {
  if (failure.kind === "credentialRejected") return "forgetAndPair";
  if (failure.kind === "fingerprintChanged") return "refuseServer";
  return "stay";
}

export const REVOKED_NOTICE = "This browser was signed out: the server no longer accepts its key (the device was revoked or removed). Pair again with a new code.";
const SIGNED_OUT_NOTICE = "Signed out on this browser. The server still lists this device until its owner revokes it.";

/** The daemon build's root: decides between the pairing screen, a problem
    screen, and the dashboard, and owns the one ProjectionStore of the
    signed-in session. */
export function DaemonRoot(props: { access: BrowserAccess; initial?: GateState; githubReturn?: PendingGitHubReturn }) {
  const { access } = props;
  const [gate, setGate] = useState<GateState>(props.initial ?? { kind: "checking" });
  const [scope, setScope] = useState<AccessDeviceScope | null>(null);

  const begin = useCallback(() => {
    setGate({ kind: "checking" });
    void (async () => {
      const problem = await access.problem();
      if (problem) { setGate({ kind: "browserProblem", problem }); return; }
      let credential: DeviceCredential | null;
      try {
        credential = await access.loadCredential();
      } catch {
        setGate({ kind: "storageProblem" });
        return;
      }
      setGate(credential ? { kind: "signedIn", credential } : { kind: "pairing", notice: null });
    })();
  }, [access]);

  useEffect(() => {
    if (!props.initial) begin();
  }, [begin, props.initial]);

  const forget = useCallback(async (notice: string | null) => {
    try {
      await access.forget();
    } catch {
      setGate({ kind: "storageProblem" });
      return;
    }
    setScope(null);
    setGate({ kind: "pairing", notice });
  }, [access]);

  const onPair = useCallback(async (input: { pairingCode: string }): Promise<string | null> => {
    try {
      const credential = await access.pair(input);
      setScope(credential.scope);
      setGate({ kind: "signedIn", credential });
      return null;
    } catch (error) {
      return error instanceof AccessFailure ? error.message : "Pairing failed. Try again with a new code.";
    }
  }, [access]);

  switch (gate.kind) {
    case "checking":
      return <CheckingScreen />;
    case "browserProblem":
      return <BrowserProblemScreen problem={gate.problem} />;
    case "storageProblem":
      return <StorageProblemScreen onRetry={begin} />;
    case "pairing":
      return <PairingScreen notice={gate.notice} onPair={onPair} />;
    case "fingerprintChanged":
      return <FingerprintChangedScreen pairedFingerprint={gate.credential.serverFingerprint} onForget={() => void forget(null)} />;
    case "signedIn":
      return <SignedIn
        key={gate.credential.deviceId}
        access={access}
        githubReturn={props.githubReturn}
        credential={gate.credential}
        scope={scope ?? gate.credential.scope}
        onScope={setScope}
        onSignOut={() => void forget(SIGNED_OUT_NOTICE)}
        onAccessProblem={(failure) => {
          const outcome = accessProblemOutcome(failure);
          if (outcome === "forgetAndPair") void forget(REVOKED_NOTICE);
          else if (outcome === "refuseServer") setGate({ kind: "fingerprintChanged", credential: gate.credential });
        }}
      />;
  }
}

function SignedIn(props: {
  access: BrowserAccess;
  githubReturn: PendingGitHubReturn | undefined;
  credential: DeviceCredential;
  scope: AccessDeviceScope;
  onScope: (scope: AccessDeviceScope) => void;
  onSignOut: () => void;
  onAccessProblem: (failure: AccessFailure) => void;
}) {
  const { access, credential, onScope, onAccessProblem } = props;
  // One store per signed-in credential. Callbacks are read through a ref so
  // re-renders never reconnect.
  const latest = useRef({ onScope, onAccessProblem });
  latest.current = { onScope, onAccessProblem };
  const store = useMemo(() => new ProjectionStore(access.transport(credential, {
    onScope: (scope) => latest.current.onScope(scope),
    onAccessProblem: (failure) => latest.current.onAccessProblem(failure),
  })), [access, credential, latest]);
  useEffect(() => {
    store.start();
    return () => store.stop();
  }, [store]);
  const terminals = useMemo(() => access.terminals?.(credential, {
    onAccessProblem: (failure) => latest.current.onAccessProblem(failure),
  }) ?? null, [access, credential, latest]);
  return <App source={store} terminals={terminals} account={{ role: roleOfScope(props.scope), onSignOut: props.onSignOut }} {...(props.githubReturn ? { githubReturn: props.githubReturn } : {})} />;
}
