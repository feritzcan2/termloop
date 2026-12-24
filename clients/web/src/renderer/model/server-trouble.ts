import type { ContainerRuntimeState } from "@termloop/contract/current";
import type { SetupReadiness } from "../state/server-readiness.js";
import type { Route } from "../state/route.js";
import type { TeamsSnapshot } from "../state/teams-snapshot.js";
import { dockerDown, downTitle } from "./docker-down.js";
import { cleanLine } from "./untrusted.js";
import { agentDecides } from "./workflow-facts.js";

/** Something the server had once and lost, in one line, with where to put it
    right. */
export type ServerTrouble = Readonly<{ words: string; fix: string; view: Extract<Route["view"], "docker" | "teamRuntimes" | "github"> }>;

/** The agent programs that steps of any Project run on. */
function programsInUse({ projects, teamAgents }: TeamsSnapshot): ReadonlySet<string> {
  const used = projects.flatMap(({ playbook }) => playbook?.milestones ?? []).filter(agentDecides).flatMap((step) => [step.teamAgentId, step.fixerTeamAgentId]);
  return new Set(teamAgents?.agents.filter((agent) => used.includes(agent.id)).map((agent) => agent.provider));
}

export function serverTroubles(snapshot: TeamsSnapshot, readiness: SetupReadiness | null, runtime: ContainerRuntimeState | undefined): readonly ServerTrouble[] {
  const troubles: ServerTrouble[] = [];
  const down = dockerDown(runtime);
  if (down) troubles.push({ words: `${downTitle(down)}, so agents that write code or run tests wait.`, fix: "Open Docker", view: "docker" });
  if (!readiness) return troubles;
  const used = programsInUse(snapshot);
  for (const agent of readiness.agents) {
    if (agent.usable || agent.setup?.operation || !used.has(agent.agentId)) continue;
    const signIn = agent.setup?.action === "signIn";
    troubles.push({ words: `${agent.label} is not ${signIn ? "signed in" : "installed"}, so its agents wait.`, fix: signIn ? "Sign in" : "Open Runtimes", view: "teamRuntimes" });
  }
  const github = githubTrouble(readiness);
  if (github) troubles.push({ words: github, fix: "Open GitHub", view: "github" });
  return troubles;
}

function githubTrouble({ github, githubStatus }: SetupReadiness): string | null {
  if (githubStatus?.state === "unusable") return "The server cannot use its GitHub App, so its GitHub work is paused.";
  if (githubStatus?.tokensUnreadable) return "The stored GitHub access tokens cannot be read.";
  const lost = githubStatus?.tokens?.filter((token) => token.state !== "accepted").map((token) => cleanLine(token.owner, 40)) ?? [];
  if (lost.length) return `GitHub no longer accepts the access token for ${lost.join(", ")}.`;
  return github.ok === false ? "This server has no access to GitHub any more." : null;
}
