import { rendererErrorReport, type RendererErrorReport } from "../../renderer-error-report.js";
import { desktopApi } from "./desktop-api.js";

type ErrorTarget = Pick<Window, "addEventListener" | "removeEventListener">;

/**
 * Relays uncaught renderer errors, including React render errors that no
 * boundary caught, to the main process for error reporting. The main process
 * decides whether reporting is on.
 */
export function installRendererErrorReporting(
  target: ErrorTarget = window,
  send: (report: RendererErrorReport) => Promise<unknown> = (report) => desktopApi.rendererErrorReport(report),
): () => void {
  const relay = (report: RendererErrorReport) => {
    try {
      void send(report).catch(() => undefined);
    } catch {
      // Reporting must never raise a second error.
    }
  };
  const onError = (event: ErrorEvent) => relay(rendererErrorReport("error", event.error, event.message));
  const onRejection = (event: PromiseRejectionEvent) => relay(rendererErrorReport("unhandledRejection", event.reason));
  target.addEventListener("error", onError);
  target.addEventListener("unhandledrejection", onRejection);
  return () => {
    target.removeEventListener("error", onError);
    target.removeEventListener("unhandledrejection", onRejection);
  };
}
