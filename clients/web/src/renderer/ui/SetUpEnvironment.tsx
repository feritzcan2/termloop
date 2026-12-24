import { createContext, useContext } from "react";
import { routeHref } from "../state/route.js";

/** Whether this connection may set up a Project's run environment. */
export const MaySetUpEnvironment = createContext(false);

/** Behind a reason that is the missing run environment: where an admin sets
    it up. Nothing for anyone else, who has only the reason. */
export function SetUpEnvironment(props: { projectId: string; missing?: boolean }) {
  const may = useContext(MaySetUpEnvironment);
  return may && props.missing !== false ? <> <a className="set-up-link" href={routeHref({ view: "projectSettings", projectId: props.projectId, section: "runEnvironment" })}>Set up</a></> : null;
}
