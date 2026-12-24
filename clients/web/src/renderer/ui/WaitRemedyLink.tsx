import { createContext, useContext } from "react";
import type { WaitRemedy } from "../model/wait-remedy.js";
import { routeHref } from "../state/route.js";

/** Whether this connection sees the page about Docker. */
export const MaySeeDocker = createContext(false);

export const SeeDocker = () => <a className="remedy-link" href={routeHref({ view: "docker" })}>See Docker</a>;

/** Behind what an agent waits for: the page that says why, or ends it. */
export function WaitRemedyLink(props: { projectId: string; remedy?: WaitRemedy | null }) {
  const docker = useContext(MaySeeDocker);
  const { remedy = "runEnvironment" } = props;
  if (remedy === "docker") return docker ? <> <SeeDocker /></> : null;
  return remedy ? <> <a className="remedy-link" href={routeHref({ view: "projectSettings", projectId: props.projectId, section: "runEnvironment" })}>Why?</a></> : null;
}
