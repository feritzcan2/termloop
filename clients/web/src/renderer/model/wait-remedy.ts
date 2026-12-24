/** Where an admin ends a wait: the Project's run environment, or the page
    about Docker. */
export type WaitRemedy = "runEnvironment" | "docker";

/** Why something that needs a container waits for Docker itself. */
export const DOCKER_WAITS = {
  engineMemory: "Docker has no memory free for it now. It starts when there is enough.",
  engineRestarting: "Docker is being given more memory. It starts after that.",
} as const;

/** The same for something that does not wait but was refused. */
export const DOCKER_REFUSALS = {
  engineMemory: "Docker has no memory free for it now. Try again when a command has ended.",
  engineRestarting: "Docker is being given more memory now. Try again after that.",
} as const;

/** Null for any other reason. */
export function dockerWait(reason: string | null | undefined): string | null {
  return reason === "engineMemory" || reason === "engineRestarting" ? DOCKER_WAITS[reason] : null;
}

/** Null for a reason that ends by itself or is mended elsewhere. */
export function waitRemedy(reason: string | null | undefined): WaitRemedy | null {
  return reason === "runEnvironmentMissing" || reason === "runEnvironmentOff" ? "runEnvironment" : dockerWait(reason) || reason === "containerRuntimeUnavailable" ? "docker" : null;
}
