import { StrictMode, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { ProjectionStore } from "./state/projection-store.js";
import type { TeamsTransport } from "./transport/teams-transport.js";
import type { TerminalViewerPort } from "./terminal-watch.js";
import { App } from "./ui/App.js";
import "../styles/dashboard.css";

/** Renders an entry point's root element on `#root`. */
export function mountDashboard(content: ReactNode): void {
  const root = document.querySelector<HTMLElement>("#root");
  if (!root) throw new Error("dashboard root is missing");
  createRoot(root).render(<StrictMode>{content}</StrictMode>);
}

/** Mounts the dashboard fed by the transport the entry point chose. The
    daemon entry point puts its sign-in gate (`DaemonRoot`) in front of the
    same `App`; no view knows which transport feeds it. */
export function startDashboard(transport: TeamsTransport, terminals?: TerminalViewerPort): void {
  const store = new ProjectionStore(transport);
  store.start();
  mountDashboard(<App source={store} terminals={terminals ?? null} />);
}
