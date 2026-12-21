import type { AccessDeviceScope, ParamsFor, ResultFor } from "@termloop/contract/current";
import type { ControlConnection } from "../../access/access-connection.js";
import type { ConnectionIdentity } from "../../state/decision.js";
import { isDashboardMethod } from "./daemon-snapshot.js";

/** Every control method that changes server state which the dashboard may
    ever send: a hand-given Playbook decision, nothing else. Kept apart from
    the read list (`DASHBOARD_METHODS`) so neither can widen the other. */
export const DASHBOARD_WRITE_METHODS = ["playbook.taskPositionSet"] as const;

export type DashboardWriteMethod = (typeof DASHBOARD_WRITE_METHODS)[number];

export function isDashboardWriteMethod(method: string): method is DashboardWriteMethod {
  return (DASHBOARD_WRITE_METHODS as readonly string[]).includes(method) && !isDashboardMethod(method);
}

/** Whether this connection may send `method`. Both scopes come from the
    daemon: the one its sign-in answer reported and the one
    `system.connectionIdentity` reported. A write needs both to say full;
    a missing identity, a read-only scope on either, or a method outside the
    write list is refused. */
export function writeAllowed(
  method: string,
  connectionScope: AccessDeviceScope,
  identity: ConnectionIdentity | null,
): method is DashboardWriteMethod {
  return isDashboardWriteMethod(method) && connectionScope === "full" && identity?.scope === "full";
}

export class WriteRefused extends Error {
  constructor(method: string) {
    super(`the dashboard does not send ${method} on this connection`);
    this.name = "WriteRefused";
  }
}

export type DashboardWrites = Readonly<{
  call: <M extends DashboardWriteMethod>(method: M, params: ParamsFor<M>) => Promise<ResultFor<M>>;
}>;

/** Restricts a connection to the dashboard's writes, at run time, for a
    full-scope session only. */
export function dashboardWrites(connection: ControlConnection, identity: ConnectionIdentity | null): DashboardWrites {
  return {
    call: (method, params) => writeAllowed(method, connection.scope, identity)
      ? connection.call(method, params)
      : Promise.reject(new WriteRefused(String(method))),
  };
}
