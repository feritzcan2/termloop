import type { TeamAgentDto } from "@termloop/contract/current";
import { routeHref } from "../state/route.js";
import type { TeamsSnapshot } from "../state/teams-snapshot.js";
import { TEAM_AGENT_PERMISSIONS } from "../state/team.js";
import { cleanLine } from "./untrusted.js";

const PROVIDER_LABELS: Record<string, string> = { claude: "Claude", codex: "Codex" };

export function providerLabel(provider: string): string {
  return PROVIDER_LABELS[provider] ?? cleanLine(provider, 60);
}

/** "Claude · opus · high reasoning"; what is not chosen is the default. */
export function engineLabel(agent: Pick<TeamAgentDto, "provider" | "model" | "reasoning">): string {
  return [
    providerLabel(agent.provider),
    agent.model ? cleanLine(agent.model, 80) : "default model",
    ...(agent.reasoning ? [`${cleanLine(agent.reasoning, 20)} reasoning`] : []),
  ].join(" · ");
}

export function permissionLabel(permission: string): string {
  return TEAM_AGENT_PERMISSIONS.find((level) => level.id === permission)?.label ?? cleanLine(permission, 40);
}

/** Where an agent is changed, or a new one asked for: the assistant of a
    Project that uses it, else of the chosen or the first one. Null without a
    Project. */
export function askAboutAgents(snapshot: TeamsSnapshot, agent: TeamAgentDto | null, chosen: string | null = null): string | null {
  const projectId = agent?.attachments.find((attachment) => attachment.active)?.projectId ?? chosen ?? snapshot.projects[0]?.project.id;
  return projectId ? routeHref({ view: "workflow", projectId, ask: agent ? { kind: "teamAgent", id: agent.id } : "new-agent" }) : null;
}
