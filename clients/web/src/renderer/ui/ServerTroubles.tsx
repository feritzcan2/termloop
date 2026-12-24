import { useEffect, useState } from "react";
import type { ContainerRuntimeState } from "@termloop/contract/current";
import { serverTroubles } from "../model/server-trouble.js";
import type { ProjectSetupPort } from "../state/project-setup.js";
import { routeHref, type Route } from "../state/route.js";
import type { SetupReadiness } from "../state/server-readiness.js";
import type { TeamsSnapshot } from "../state/teams-snapshot.js";

/** Reading it has the server run the agent programs and ask GitHub. */
const READ_EVERY_MS = 5 * 60_000;

/** At the top of every page while something the server needs is lost. The
    page that puts it right says so itself. For an admin. */
export function ServerTroubles(props: { snapshot: TeamsSnapshot; setup: ProjectSetupPort; connected: boolean; route: Route; runtime: ContainerRuntimeState | undefined }) {
  const { setup, connected, route } = props;
  const [readiness, setReadiness] = useState<SetupReadiness | null>(null);
  // Read again when its page was left: it may be right now.
  const fixing = route.view === "teamRuntimes" || route.view === "github";
  useEffect(() => {
    if (!connected || fixing) return;
    let current = true;
    const read = () => void setup.readiness(true).then((result) => { if (current && result.ok) setReadiness(result.value); });
    read();
    const timer = setInterval(read, READ_EVERY_MS);
    return () => { current = false; clearInterval(timer); };
  }, [setup, connected, fixing]);
  return serverTroubles(props.snapshot, readiness, props.runtime).filter((trouble) => trouble.view !== route.view).map((trouble) => <div key={trouble.words} className="trouble-banner" role="status">
    <p>{trouble.words}</p>
    <a className="button setup-small" href={routeHref({ view: trouble.view })}>{trouble.fix}</a>
  </div>);
}
