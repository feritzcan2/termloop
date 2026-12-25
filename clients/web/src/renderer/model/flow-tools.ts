import type { TeamAgentDto } from "@termloop/contract/current";
import { toolParts } from "./outside-tools.js";
import { cleanLine } from "./untrusted.js";

/** The mark of a product stands only for something that is really it: a Team
    agent's provider, or an outside service by the name of its tools. */
export type FlowMark = "github" | "claude" | "codex" | "slack" | "newRelic" | "atlassian" | "service" | "agent";

const PROVIDERS: Readonly<Record<string, FlowMark>> = { claude: "claude", codex: "codex" };

export function providerMark(provider: string | undefined): FlowMark {
  return PROVIDERS[provider ?? ""] ?? "agent";
}

const SERVICES: readonly (readonly [RegExp, FlowMark])[] = [
  [/\bslack\b/i, "slack"], [/\bnew ?relic\b/i, "newRelic"], [/\b(atlassian|jira|confluence)\b/i, "atlassian"], [/\bgithub\b/i, "github"],
];

/** By the service's own name and nothing else; any other gets a plug. */
export function serviceMark(service: string): FlowMark {
  return SERVICES.find(([name]) => name.test(service.replace(/-/g, " ")))?.[1] ?? "service";
}

const SERVICE_NAMES: Partial<Record<FlowMark, string>> = { slack: "Slack", newRelic: "New Relic", atlassian: "Atlassian", github: "GitHub" };

/** A service an agent named, as people write it. */
export function serviceName(reference: string | null | undefined): string {
  const name = cleanLine(reference, 60);
  return SERVICE_NAMES[serviceMark(name)] ?? (name || "a service it needs");
}

/** One thing an agent can use, named on its card. */
export type FlowTool = Readonly<{ mark: FlowMark | null; name: string; /** What is behind it, on hover and for a screen reader. */ detail: string }>;

/** A service is one mark, however many of its tools are allowed. */
export function serviceTools(names: readonly string[], whole: readonly string[] = []): FlowTool[] {
  const services = new Map<string, string[]>();
  for (const { service, tool } of names.map(toolParts)) services.set(service, [...services.get(service) ?? [], tool]);
  return [...[...services].map(([service, tools]) => ({ mark: serviceMark(service), name: service || tools[0]!, detail: `${service ? `${service}: ` : ""}${tools.join(", ")}` })), ...whole.map((service) => ({ mark: serviceMark(service), name: serviceName(service), detail: `Everything in ${serviceName(service)}` }))];
}

type Known = Partial<Pick<TeamAgentDto, "outsideTools" | "outsideServices">> | undefined;

/** What sets an agent that answers a step apart: every one reads the code
    and the CI results, so only its own services are told. */
export function answeringTools(agent: Known): FlowTool[] {
  return serviceTools(agent?.outsideTools ?? [], agent?.outsideServices);
}

const SHOWN = 3;

/** At most three: the last one counts what is not shown. */
export function foldedTools(tools: readonly FlowTool[]): readonly FlowTool[] {
  if (tools.length <= SHOWN) return tools;
  const hidden = tools.slice(SHOWN - 1);
  return [...tools.slice(0, SHOWN - 1), { mark: null, name: `+${hidden.length}`, detail: hidden.map((tool) => tool.detail).join("; ") }];
}
