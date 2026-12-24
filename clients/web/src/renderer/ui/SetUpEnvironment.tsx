import { createContext, useContext } from "react";
import type { WaitRemedy } from "../model/wait-remedy.js";
import { routeHref } from "../state/route.js";

/** Whether this connection may set up a Project's run environment. */
export const MaySetUpEnvironment = createContext(false);

/** Behind a reason that is the missing run environment, or too little memory:
    where an admin ends it. Nothing for anyone else, who has only the reason. */
export function SetUpEnvironment(props: { projectId: string; remedy?: WaitRemedy | null }) {
  const may = useContext(MaySetUpEnvironment);
  const { remedy = "runEnvironment" } = props;
  if (!may || !remedy) return null;
  return remedy === "docker" ? <> <SeeDocker /></>
    : <> <a className="set-up-link" href={routeHref({ view: "projectSettings", projectId: props.projectId, section: "runEnvironment" })}>Set up</a></>;
}

export const SeeDocker = () => <a className="set-up-link" href={routeHref({ view: "docker" })}>See Docker</a>;
