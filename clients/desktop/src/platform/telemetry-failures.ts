import { TermLoopControlError } from "@termloop/contract/current";

/// What an error report may say about a failed daemon request: the command and
/// a fixed classification. The daemon's own sentence can name folders, so it is
/// never part of the report.
export type ControlFailure = {
  method: string;
  kind: "timeout" | "internal" | "git" | "terminal" | "store" | "other";
  gitOperation?: string;
  gitFailure?: string;
};

/// Commands that create a worktree or start an Agent. Elsewhere a refused
/// command is ordinary product behavior.
const WATCHED_METHODS: ReadonlySet<string> = new Set([
  "task.provisionWorktree",
  "task.previewAgent",
  "task.launchAgent",
  "session.previewAgent",
  "session.launchAgent",
  "quickAction.preview",
  "quickAction.launch",
]);

/// The user's machine or repository explains these, and the app already says so.
const EXPECTED_REFUSALS = [
  /agent CLI for [\w-]+ (?:was not found on the launch PATH|exists but cannot be launched)/u,
  /^Git is unavailable$/u,
  /^repository permission was denied$/u,
  /^repository is unavailable$/u,
  /^repository metadata is corrupt$/u,
  /^repository format is unsupported$/u,
  /^remote branch could not be fetched$/u,
  /^worktree is locked$/u,
];

const GIT_FAILURE = /^Git operation (\w{1,40}) failed \((\w{1,40})\)$/u;

/** Classifies a failure worth reporting; expected refusals return nothing. */
export function unexpectedControlFailure(
  method: string,
  error: unknown,
  local: boolean,
): ControlFailure | undefined {
  if (!(error instanceof TermLoopControlError)) {
    // A remote computer that stops answering is usually its network.
    return local && error instanceof Error && error.message === "request timeout"
      ? { method, kind: "timeout" }
      : undefined;
  }
  if (error.code === "internal") return { method, kind: "internal" };
  if (error.code !== "operationFailed" || !WATCHED_METHODS.has(method)) return undefined;
  if (EXPECTED_REFUSALS.some((refusal) => refusal.test(error.message))) return undefined;
  const git = GIT_FAILURE.exec(error.message);
  if (git) {
    // A full disk is the user's to fix; the app shows the reason.
    return git[2] === "DiskFull"
      ? undefined
      : { method, kind: "git", gitOperation: git[1]!, gitFailure: git[2]! };
  }
  if (error.message.startsWith("terminal failed:")) return { method, kind: "terminal" };
  if (error.message.startsWith("store failed:")) return { method, kind: "store" };
  return { method, kind: "other" };
}

/** How a daemon this desktop spawned ended without being asked to stop. */
export type BundledDaemonExit = {
  phase: "startup" | "running";
  code: number | null;
  signal: string | null;
};

/// Signing out, restarting the computer, or stopping the daemon by hand.
const REQUESTED_STOP_SIGNALS: ReadonlySet<string> = new Set(["SIGTERM", "SIGINT", "SIGHUP"]);

export function unexpectedDaemonExit(exit: BundledDaemonExit): boolean {
  if (exit.phase === "startup") return true;
  if (exit.signal) return !REQUESTED_STOP_SIGNALS.has(exit.signal);
  return exit.code !== 0;
}
