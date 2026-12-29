import { describe, expect, it } from "vitest";
import { agentSessionBusy, sessionsOnOtherAccounts } from "../src/renderer/agent-account-switch-preference.js";
import type { AgentStatus, Session } from "../src/renderer/model.js";

// Keyed by the generated status type, so a new status has to be decided here.
const busyByStatus: Record<AgentStatus["status"], boolean> = {
  unknown: false,
  working: true,
  awaitingInput: false,
  idle: false,
  compacting: true,
  failed: false,
  interrupted: false,
  exited: false,
};

function session(id: string, accountId: string, lifecycle: Session["lifecycle_state"] = "running") {
  return { id, kind: "Agent", lifecycle_state: lifecycle, process: { agent_id: "claude" }, agent_account_id: accountId };
}

describe("agentSessionBusy", () => {
  it.each(Object.entries(busyByStatus))("reports %s as busy: %s", (status, busy) => {
    expect(agentSessionBusy(status)).toBe(busy);
  });

  it("does not treat a Session without a status as busy", () => {
    expect(agentSessionBusy(undefined)).toBe(false);
  });
});

describe("sessionsOnOtherAccounts", () => {
  it("leaves out an ended Session that is pinned to another account", () => {
    const running = session("running", "default");
    const ended = session("ended", "default", "exited");
    expect(sessionsOnOtherAccounts([ended, running], "claude", "work")).toEqual([running]);
    expect(sessionsOnOtherAccounts([ended], "claude", "work")).toEqual([]);
  });
});
