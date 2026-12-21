import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { ProjectionStore } from "./state/projection-store.js";
import type { TeamsTransport } from "./transport/teams-transport.js";
import { App } from "./ui/App.js";
import "../styles/dashboard.css";

/** Mounts the dashboard on `#root`, fed by whichever transport the entry
    point chose. This is the only place a transport meets the views. */
export function startDashboard(transport: TeamsTransport): void {
  const root = document.querySelector<HTMLElement>("#root");
  if (!root) throw new Error("dashboard root is missing");
  const store = new ProjectionStore(transport);
  store.start();
  createRoot(root).render(
    <StrictMode>
      <App source={store} />
    </StrictMode>,
  );
}
