import type { ContainerRuntimeState } from "@termloop/contract/current";
import type { SetupReadiness } from "../state/server-readiness.js";
import type { Route } from "../state/route.js";
import type { TeamsSnapshot } from "../state/teams-snapshot.js";
import { dockerDown, downTitle } from "./docker-down.js";
import { cleanLine } from "./untrusted.js";
import { agentDecides } from "./workflow-facts.js";

/** Something the server had once and lost, in one line, with where to put it
    right. */
export type ServerTrouble = Readonly<{ words: string; /** The same for a mark, without what follows from it. */ mark: string; /** What to do, as a line of the menu. */ todo: string; fix: string; view: Extract<Route["view"], "docker" | "teamRuntimes" | "github"> }>;

/** The agent programs that steps of any Project run on. */
function programsInUse({ projects, teamAgents }: TeamsSnapshot): ReadonlySet<string> {
  const used = projects.flatMap(({ playbook }) => playbook?.milestones ?? []).filter(agentDecides).flatMap((step) => [step.teamAgentId, step.fixerTeamAgentId]);
  return new Set(teamAgents?.agents.filter((agent) => used.includes(agent.id)).map((agent) => agent.provider));
}

export function serverTroubles(snapshot: TeamsSnapshot, readiness: SetupReadiness | null, runtime: ContainerRuntimeState | undefined): readonly ServerTrouble[] {
  const troubles: ServerTrouble[] = [];
  const down = dockerDown(runtime);
  if (down) troubles.push({ words: `${downTitle(down)}, so agents that write code or run tests wait.`, mark: downTitle(down), todo: down === "programMissing" ? "Install Docker" : "Start Docker", fix: "Open Docker", view: "docker" });
  if (!readiness) return troubles;
  const used = programsInUse(snapshot);
  for (const agent of readiness.agents) {
    if (agent.usable || agent.setup?.operation || !used.has(agent.agentId)) continue;
    const signIn = agent.setup?.action === "signIn";
    const mark = `${agent.label} is not ${signIn ? "signed in" : "installed"}`;
    troubles.push({ words: `${mark}, so its agents wait.`, mark, todo: `${signIn ? "Sign in" : "Install"} ${agent.label}`, fix: signIn ? "Sign in" : "Open Runtimes", view: "teamRuntimes" });
  }
  const github = githubTrouble(readiness);
  if (github) troubles.push({ ...github, fix: "Open GitHub", view: "github" });
  return troubles;
}

function githubTrouble({ github, githubStatus }: SetupReadiness): Pick<ServerTrouble, "words" | "mark" | "todo"> | null {
  const mark = "GitHub does not work";
  if (githubStatus?.state === "unusable") return { words: "The server cannot use its GitHub App, so its GitHub work is paused.", mark, todo: "Repair the GitHub App" };
  if (githubStatus?.tokensUnreadable) return { words: "The stored GitHub access tokens cannot be read.", mark, todo: "Give GitHub access again" };
  const lost = githubStatus?.tokens?.filter((token) => token.state !== "accepted").map((token) => cleanLine(token.owner, 40)) ?? [];
  if (lost.length) return { words: `GitHub no longer accepts the access token for ${lost.join(", ")}.`, mark, todo: `Replace the GitHub token for ${lost.join(", ")}` };
  return github.ok === false ? { words: "This server has no access to GitHub any more.", mark: "GitHub is not connected", todo: "Connect GitHub" } : null;
}
