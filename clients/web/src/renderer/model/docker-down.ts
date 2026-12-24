import type { ContainerRuntimeState } from "@termloop/contract/current";
import type { DockerStep } from "./docker-model.js";

/** Docker is not there at all, or does not answer. */
export type DockerDown = Exclude<ContainerRuntimeState, "available">;

/** Null while it runs, and on a server that does not say. */
export function dockerDown(runtime: ContainerRuntimeState | undefined): DockerDown | null {
  return runtime === "programMissing" || runtime === "engineNotAnswering" ? runtime : null;
}

export const downTitle = (down: DockerDown, program = "Docker") => `${program} is not ${down === "programMissing" ? "installed" : "running"}`;

export const WITHOUT_DOCKER = "Agents that write code or run tests wait. Those that only read go on.";

export const DOWN_STEPS: Record<DockerDown, Readonly<{ steps: readonly DockerStep[]; /** When it is there already. */ otherwise: string }>> = {
  programMissing: {
    steps: [
      { text: "Install Docker on the server's computer.", link: { label: "Get Docker", href: "https://docs.docker.com/get-started/get-docker/" } },
      { text: "Open it once." },
      { text: "Done. This page notices by itself." },
    ],
    otherwise: "Is it installed already? Then the server does not find it on its PATH.",
  },
  engineNotAnswering: {
    steps: [
      { text: "Start it on the server's computer.", tools: [{ tool: "Docker Desktop", words: "Open it" }, { tool: "Linux", command: "sudo systemctl start docker" }] },
      { text: "Done. This page notices by itself." },
    ],
    otherwise: "Is it running already? Then the server's account may not be allowed to use it.",
  },
};
