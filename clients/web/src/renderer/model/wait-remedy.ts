/** Where an admin ends a wait: the Project's run environment, or the page
    about Docker. */
export type WaitRemedy = "runEnvironment" | "docker";

export const ENGINE_MEMORY_WAIT = "Docker has no memory free for it now. It starts when there is enough.";

/** Null for a reason that ends by itself or is mended elsewhere. */
export function waitRemedy(reason: string | null | undefined): WaitRemedy | null {
  return reason === "runEnvironmentMissing" || reason === "runEnvironmentOff" ? "runEnvironment" : reason === "engineMemory" ? "docker" : null;
}
