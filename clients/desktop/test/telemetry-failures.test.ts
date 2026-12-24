import { TermLoopControlError, type ErrorCode } from "@termloop/contract/current";
import { describe, expect, it } from "vitest";

import { unexpectedControlFailure, unexpectedDaemonExit } from "../src/platform/telemetry-failures.js";

const refusal = (message: string, code: ErrorCode = "operationFailed") => new TermLoopControlError(message, code, undefined);

describe("control failure reports", () => {
  it("names the Git step of a failed worktree", () => {
    expect(unexpectedControlFailure("task.provisionWorktree", refusal("Git operation addWorktree failed (Exit)"), true))
      .toEqual({ method: "task.provisionWorktree", kind: "git", gitOperation: "addWorktree", gitFailure: "Exit" });
  });

  it("classifies a launch failure without its text", () => {
    const failure = unexpectedControlFailure("session.launchAgent", refusal("terminal failed: /Volumes/secret/project"), true);
    expect(failure).toEqual({ method: "session.launchAgent", kind: "terminal" });
  });

  it.each([
    "agent CLI for codex was not found on the launch PATH",
    "terminal failed: agent CLI for claude exists but cannot be launched",
    "remote branch could not be fetched",
    "Git operation addWorktree failed (DiskFull)",
  ])("leaves out a refusal the user can act on: %s", (message) => {
    expect(unexpectedControlFailure("task.launchAgent", refusal(message), true)).toBeUndefined();
  });

  it("leaves out conflicts and refusals of other commands", () => {
    expect(unexpectedControlFailure("task.provisionWorktree", refusal("branch is held", "conflict"), true)).toBeUndefined();
    expect(unexpectedControlFailure("task.push", refusal("the commit was rejected"), true)).toBeUndefined();
  });

  it("reports internal errors of any command, and timeouts only on this computer", () => {
    expect(unexpectedControlFailure("project.list", refusal("internal", "internal"), false)?.kind).toBe("internal");
    expect(unexpectedControlFailure("session.listDeleted", new Error("request timeout"), true)?.kind).toBe("timeout");
    expect(unexpectedControlFailure("session.listDeleted", new Error("request timeout"), false)).toBeUndefined();
    expect(unexpectedControlFailure("session.listDeleted", new Error("connection closed"), true)).toBeUndefined();
  });
});

describe("daemon exit reports", () => {
  it("keeps crashes and failed starts, not requested stops", () => {
    expect(unexpectedDaemonExit({ phase: "running", code: null, signal: "SIGSEGV" })).toBe(true);
    expect(unexpectedDaemonExit({ phase: "running", code: 101, signal: null })).toBe(true);
    expect(unexpectedDaemonExit({ phase: "running", code: null, signal: "SIGTERM" })).toBe(false);
    expect(unexpectedDaemonExit({ phase: "running", code: 0, signal: null })).toBe(false);
    expect(unexpectedDaemonExit({ phase: "startup", code: 1, signal: null })).toBe(true);
  });
});
