import { sameOriginEndpoints } from "../access/access-connection.js";
import { createBrowserAccess } from "../access/browser-access.js";
import { createIndexedDbCredentialStore } from "../access/credential-store.js";
import { currentBrowserEnvironment } from "../access/device-key.js";
import { mountDashboard } from "../index.js";
import { receiveGitHubReturn } from "../state/github-app.js";
import { routeHref } from "../state/route.js";
import { DaemonRoot } from "../ui/DaemonRoot.js";

/** Entry point for the build the daemon serves (dist/): signs this browser in
    over the access plane of the origin that served the page (`/pair`,
    `/control`, and `/terminal` to watch terminals), then shows the
    dashboard through the daemon transport. */
const githubReturn = receiveGitHubReturn(window.location, window.history, routeHref({ view: "github" }), () => window.sessionStorage);
const environment = currentBrowserEnvironment();
const access = createBrowserAccess({
  environment,
  store: createIndexedDbCredentialStore(environment.hasIndexedDb ? globalThis.indexedDB : undefined),
  socketFactory: (url) => new WebSocket(url),
  terminalSocketFactory: (url) => new WebSocket(url),
  endpoints: sameOriginEndpoints(window.location),
});
mountDashboard(<DaemonRoot access={access} githubReturn={githubReturn} />);
