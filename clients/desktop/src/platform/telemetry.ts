import { existsSync } from "node:fs";
import os from "node:os";
import path from "node:path";

import {
  IPCMode,
  captureException,
  captureMessage,
  childProcessIntegration,
  close,
  contextLinesIntegration,
  dedupeIntegration,
  electronContextIntegration,
  eventFiltersIntegration,
  functionToStringIntegration,
  init,
  linkedErrorsIntegration,
  mainProcessSessionIntegration,
  normalizePathsIntegration,
  onUncaughtExceptionIntegration,
  onUnhandledRejectionIntegration,
  withScope,
} from "@sentry/electron/main";

import { parseRendererErrorReport, rendererErrorKey } from "../renderer-error-report.js";
import type { TelemetryStatus } from "../telemetry-status.js";
import {
  unexpectedControlFailure,
  unexpectedDaemonExit,
  type BundledDaemonExit,
} from "./telemetry-failures.js";
import {
  LOCAL_MARKER_FILE,
  readTelemetryEnabled,
  scrubHomeDirectory,
  telemetryDisabled,
  telemetryEnvironment,
  telemetryInstallationId,
  writeTelemetryEnabled,
} from "./telemetry-policy.js";

// Public ingestion identifier for the termloop-desktop Sentry project.
const DESKTOP_SENTRY_DSN: string | undefined = "https://09427d44856b58e4f5bee51c0f54a4dc@o4511248981164032.ingest.de.sentry.io/4512508818227280";

export type DesktopTelemetryOptions = {
  packaged: boolean;
  smoke: boolean;
  version: string;
  userDataPath: string;
  environment: NodeJS.ProcessEnv;
};

let configured: DesktopTelemetryOptions | undefined;
let running = false;

function unavailable(options: DesktopTelemetryOptions | undefined): options is undefined {
  return !options || telemetryDisabled(DESKTOP_SENTRY_DSN, options.smoke, options.environment.TERMLOOP_TELEMETRY);
}

/**
 * Sends release-health sessions and main-process error reports, plus the
 * renderer's uncaught errors relayed through `reportRendererError`, unexpected
 * daemon exits, and classified daemon request failures.
 * Breadcrumbs, minidumps, local variables, screenshots, renderer performance
 * instrumentation, IP address, and host name are never collected; home
 * directory paths are replaced with `~`. Must run before the app is ready.
 */
export function startDesktopTelemetry(options: DesktopTelemetryOptions): void {
  configured = options;
  if (unavailable(options) || !readTelemetryEnabled(options.userDataPath)) return;
  const homeDirectory = os.homedir();
  init({
    dsn: DESKTOP_SENTRY_DSN,
    release: `termloop-desktop@${options.version}`,
    environment: telemetryEnvironment({
      packaged: options.packaged,
      environmentOverride: options.environment.TERMLOOP_TELEMETRY_ENVIRONMENT,
      localMarkerExists: existsSync(path.join(options.userDataPath, LOCAL_MARKER_FILE)),
    }),
    dataCollection: { userInfo: false },
    defaultIntegrations: false,
    integrations: [
      // Count each launch immediately; TermLoop often stays open for days.
      mainProcessSessionIntegration({ sendOnCreate: true }),
      onUncaughtExceptionIntegration(),
      onUnhandledRejectionIntegration(),
      // Without minidumps, a crashed or out-of-memory process is only visible
      // through these events; the integration leaves both out by default.
      childProcessIntegration({
        events: ["abnormal-exit", "launch-failed", "integrity-failure", "crashed", "oom"],
      }),
      linkedErrorsIntegration(),
      functionToStringIntegration(),
      dedupeIntegration(),
      eventFiltersIntegration(),
      contextLinesIntegration(),
      electronContextIntegration(),
      // Runs last so app paths are normalized after context is captured.
      normalizePathsIntegration(),
    ],
    ipcMode: IPCMode.Classic,
    maxBreadcrumbs: 0,
    tracesSampleRate: 0,
    initialScope: { user: { id: telemetryInstallationId(options.userDataPath) } },
    beforeSend(event) {
      delete event.request;
      delete event.server_name;
      delete event.breadcrumbs;
      if (event.user?.id) event.user = { id: event.user.id };
      else delete event.user;
      return scrubHomeDirectory(event, homeDirectory);
    },
    beforeSendTransaction: () => null,
  });
  running = true;
}

const RENDERER_REPORT_LIMIT = 50;
const reportedRendererErrors = new Set<string>();

/** Reports a renderer error once per launch, up to a fixed number of distinct errors. */
export function reportRendererError(value: unknown): void {
  if (!running) return;
  const report = parseRendererErrorReport(value);
  if (!report) return;
  const key = rendererErrorKey(report);
  if (reportedRendererErrors.has(key) || reportedRendererErrors.size >= RENDERER_REPORT_LIMIT) return;
  reportedRendererErrors.add(key);
  const error = new Error(report.message);
  error.name = report.name;
  error.stack = report.stack ?? `${report.name}: ${report.message}`;
  withScope((scope) => {
    scope.setTag("process", "renderer");
    captureException(error, {
      mechanism: { type: report.kind === "error" ? "onerror" : "onunhandledrejection", handled: false },
    });
  });
}

const reportedControlFailures = new Set<string>();

/** Reports an unexpected daemon request failure once per launch and kind. */
export function reportControlFailure(method: string, error: unknown, local: boolean): void {
  if (!running) return;
  const failure = unexpectedControlFailure(method, error, local);
  if (!failure) return;
  const fingerprint = ["control-failure", failure.method, failure.kind, failure.gitOperation ?? "", failure.gitFailure ?? ""];
  const key = fingerprint.join("\u0000");
  if (reportedControlFailures.has(key)) return;
  reportedControlFailures.add(key);
  captureMessage(`${failure.method} failed (${[failure.kind, failure.gitOperation, failure.gitFailure].filter(Boolean).join(" ")})`, {
    level: "error",
    fingerprint,
    tags: {
      control_method: failure.method,
      failure_kind: failure.kind,
      ...(failure.gitOperation ? { git_operation: failure.gitOperation, git_failure: failure.gitFailure } : {}),
    },
  });
}

/** Reports a bundled daemon that stopped, or never started, without being asked to. */
export function reportDaemonExit(exit: BundledDaemonExit): void {
  if (!running || !unexpectedDaemonExit(exit)) return;
  const reason = exit.signal ?? (exit.code === null ? "no exit status" : `code ${exit.code}`);
  captureMessage(
    exit.phase === "startup" ? `Daemon did not start (${reason})` : `Daemon exited unexpectedly (${reason})`,
    {
      level: "fatal",
      fingerprint: ["daemon-exit", exit.phase, reason],
      tags: { daemon_phase: exit.phase, daemon_exit: reason },
    },
  );
}

export function desktopTelemetryStatus(): TelemetryStatus {
  const options = configured;
  if (unavailable(options)) return { state: "unavailable" };
  const enabled = readTelemetryEnabled(options.userDataPath);
  return { state: "available", enabled, restartRequired: enabled && !running };
}

/** Turning reporting off stops it immediately; turning it on applies at next launch. */
export async function setDesktopTelemetryEnabled(enabled: boolean): Promise<TelemetryStatus> {
  const options = configured;
  if (unavailable(options)) throw new Error("telemetryUnavailable");
  writeTelemetryEnabled(options.userDataPath, enabled);
  if (!enabled && running) {
    running = false;
    await close(2000);
  }
  return desktopTelemetryStatus();
}
