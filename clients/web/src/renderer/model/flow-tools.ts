import type { TeamAgentDto } from "@termloop/contract/current";
import { toolParts } from "./outside-tools.js";

/** The marks on the lines. A mark of a product stands only for something that is
    really it: a Team agent's provider, GitHub where TermLoop reads or writes
    it, and an outside service by the name of its tools. */
export type FlowMark = "github" | "claude" | "codex" | "slack" | "newRelic" | "atlassian" | "service" | "agent" | "person" | "checks" | "commands" | "stop" | "tick" | "action";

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

/** One thing an agent can use, as a small mark on its card. */
export type FlowTool = Readonly<{ mark: FlowMark | null; name: string; /** What is behind it, on hover and for a screen reader. */ detail: string }>;

/** A service is one mark, however many of its tools are allowed. */
export function serviceTools(names: readonly string[]): FlowTool[] {
  const services = new Map<string, string[]>();
  for (const { service, tool } of names.map(toolParts)) services.set(service, [...services.get(service) ?? [], tool]);
  return [...services].map(([service, tools]) => ({ mark: serviceMark(service), name: service || tools[0]!, detail: `${service ? `${service}: ` : ""}${tools.join(", ")}` }));
}

const COMMANDS: FlowTool = { mark: "commands", name: "Commands", detail: "Runs commands in the Project's run environment" };

type Known = Partial<Pick<TeamAgentDto, "permission" | "outsideTools">> | undefined;

/** What sets an agent that answers a step apart: every one reads the code
    and the CI results, so only its own services are told, and commands where it may run
    them and the Project has somewhere to. */
export function answeringTools(agent: Known, environment: boolean): FlowTool[] {
  return [...serviceTools(agent?.outsideTools ?? []), ...environment && (agent?.permission === "run" || agent?.permission === "write") ? [COMMANDS] : []];
}

const SHOWN = 3;

/** At most three marks: the last one counts what is not shown. */
export function foldedTools(tools: readonly FlowTool[]): readonly FlowTool[] {
  if (tools.length <= SHOWN) return tools;
  const hidden = tools.slice(SHOWN - 1);
  return [...tools.slice(0, SHOWN - 1), { mark: null, name: `+${hidden.length}`, detail: hidden.map((tool) => tool.detail).join("; ") }];
}
