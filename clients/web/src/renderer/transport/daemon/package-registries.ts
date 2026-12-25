import { TermLoopControlError, type AccessDeviceScope, type ParamsFor, type ResultFor } from "@termloop/contract/current";
import type { ControlConnection } from "../../access/access-connection.js";
import type { ConnectionIdentity } from "../../state/decision.js";
import type { PackageRegistryPort, PackageRegistryResult } from "../../state/package-registries.js";

/** All for admins, the list too, and kept apart from the dashboard's other
    lists so none widens another. The daemon refuses every one for a
    read-only device. */
export const PACKAGE_REGISTRY_METHODS = ["packageRegistry.list", "packageRegistry.give", "packageRegistry.replace", "packageRegistry.remove"] as const;

export type PackageRegistryMethod = (typeof PACKAGE_REGISTRY_METHODS)[number];

type Live = Readonly<{ connection: ControlConnection; identity: ConnectionIdentity | null }>;

export function packageRegistryAllowed(method: string, connectionScope: AccessDeviceScope, identity: ConnectionIdentity | null): method is PackageRegistryMethod {
  return (PACKAGE_REGISTRY_METHODS as readonly string[]).includes(method) && connectionScope === "full" && identity?.scope === "full";
}

/** Never the server's own words: they could repeat what was sent. */
function failureWords(error: unknown): string {
  if (!(error instanceof TermLoopControlError)) return "It could not be sent to the server.";
  if (error.code === "capabilityDenied") return "The server does not allow this device to do that.";
  if (error.code === "methodNotFound") return "This server runs an older version that cannot keep passwords.";
  if (error.code === undefined || error.code === "serviceBusy") return "The server did not answer. Try again.";
  return "The server did not take it.";
}

/** The passwords of package registries on one live connection. */
export function daemonPackageRegistries(current: () => Live | null): PackageRegistryPort {
  const send = async <M extends PackageRegistryMethod>(method: M, params: ParamsFor<M>): Promise<PackageRegistryResult<ResultFor<M>>> => {
    const live = current();
    if (!live) return { ok: false, message: "Not connected to the TermLoop server." };
    if (!packageRegistryAllowed(method, live.connection.scope, live.identity)) return { ok: false, message: "This device can only view." };
    try {
      return { ok: true, value: await live.connection.call(method, params) };
    } catch (error) {
      return { ok: false, message: failureWords(error) };
    }
  };
  return {
    list: () => send("packageRegistry.list", {}),
    give: (password) => send("packageRegistry.give", password),
    replace: (password) => send("packageRegistry.replace", password),
    remove: (host) => send("packageRegistry.remove", { host }),
  };
}
