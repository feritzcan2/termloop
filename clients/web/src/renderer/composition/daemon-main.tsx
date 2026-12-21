import { sameOriginEndpoints } from "../access/access-connection.js";
import { createBrowserAccess } from "../access/browser-access.js";
import { createIndexedDbCredentialStore } from "../access/credential-store.js";
import { currentBrowserEnvironment } from "../access/device-key.js";
import { mountDashboard } from "../index.js";
import { DaemonRoot } from "../ui/DaemonRoot.js";

/** Entry point for the build the daemon serves (dist/): signs this browser in
    over the access plane of the origin that served the page (`/pair`,
    `/control`, and `/terminal` to watch terminals), then shows the
    dashboard through the daemon transport. */
const environment = currentBrowserEnvironment();
const access = createBrowserAccess({
  environment,
  store: createIndexedDbCredentialStore(environment.hasIndexedDb ? globalThis.indexedDB : undefined),
  socketFactory: (url) => new WebSocket(url),
  terminalSocketFactory: (url) => new WebSocket(url),
  endpoints: sameOriginEndpoints(window.location),
});
mountDashboard(<DaemonRoot access={access} />);
