import { isLiveSession, type RunConfiguration, type RunRuntime, type Session } from "./model.js";

/// What starting the Project's dev servers means in one checkout right now:
/// the ones still to start, or the live terminal to open when none are left.
export type DevServerRuns = {
  /// The Project has more than one dev server.
  several: boolean;
  /// Every dev server is live in this checkout.
  running: boolean;
  /// The dev servers the action is about: the missing ones, or all of them once
  /// everything runs.
  name: string;
  missing: readonly RunConfiguration[];
  /// Set only once nothing is missing.
  openSessionId: string | undefined;
};

export function devServerConfigurations(configurations: readonly RunConfiguration[]): RunConfiguration[] {
  return configurations.filter((configuration) => configuration.kind === "devServer");
}

/// `taskId` is null for the Project's own checkout.
export function devServerRuns(
  devServers: readonly RunConfiguration[],
  runtimes: readonly RunRuntime[],
  sessions: readonly Session[],
  taskId: string | null,
): DevServerRuns | undefined {
  if (devServers.length === 0) return undefined;
  const liveSessionIds = new Set(sessions.filter(isLiveSession).map((session) => session.id));
  const missing: RunConfiguration[] = [];
  let liveSessionId: string | undefined;
  for (const configuration of devServers) {
    const live = runtimes.find((runtime) => runtime.taskId === taskId
      && runtime.configurationId === configuration.id
      && liveSessionIds.has(runtime.sessionId));
    if (live) liveSessionId ??= live.sessionId;
    else missing.push(configuration);
  }
  const running = missing.length === 0;
  return {
    several: devServers.length > 1,
    running,
    name: (running ? devServers : missing).map((configuration) => configuration.name).join(", "),
    missing,
    openSessionId: running ? liveSessionId : undefined,
  };
}
