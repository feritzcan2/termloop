import type { OutsideToolFailure, OutsideToolListResult, OutsideToolServiceDto, OutsideToolServiceStatus } from "@termloop/contract/current";
import type { StatusTone } from "../ui/icons.js";
import { cleanLine } from "./untrusted.js";

/** "mcp__claude_ai_Chat__send_message" as its service and its tool. */
export function toolParts(name: string): Readonly<{ service: string; tool: string }> {
  const [, service = "", tool = ""] = /^mcp__(.+?)__(.+)$/.exec(name) ?? [];
  return tool ? { service: cleanLine(service.replace(/^claude_ai_/, "").replace(/_/g, " "), 120), tool: cleanLine(tool, 200) } : { service: "", tool: cleanLine(name, 300) };
}

/** Every tool by its service: "Chat: find_person, send_message". */
export function toolsLabel(names: readonly string[]): string {
  const services = new Map<string, string[]>();
  for (const { service, tool } of names.map(toolParts)) services.set(service, [...services.get(service) ?? [], tool]);
  return [...services].map(([service, tools]) => `${service ? `${service}: ` : ""}${tools.join(", ")}`).join("; ");
}

export type OutsideAccess = Readonly<{ tools?: readonly string[] | undefined; outsideServices?: readonly string[] | undefined; repository?: boolean | undefined }>;

/** Everything an agent may use beyond what every agent has; empty for
    nothing. */
export function accessLabel({ tools = [], outsideServices = [], repository }: OutsideAccess): string {
  return [
    ...repository ? ["the repository and GitHub"] : [],
    ...tools.length ? [toolsLabel(tools)] : [],
    ...outsideServices.map((service) => `everything in ${cleanLine(service, 120)}`),
  ].join("; ");
}

/** Said wherever a Team agent's outside tools are looked at. */
export const READING_TOOLS_ONLY = "This agent also reads pull requests. Give it only tools that read.";

const STATUS: Record<OutsideToolServiceStatus, Readonly<{ label: string; tone: StatusTone }>> = {
  connected: { label: "Connected", tone: "passed" },
  needsSignIn: { label: "Needs sign-in", tone: "waiting" },
  failed: { label: "Failed", tone: "blocked" },
  pending: { label: "Not ready", tone: "waiting" },
  unknown: { label: "Unknown", tone: "notRecorded" },
};

export const FAILURES: Record<OutsideToolFailure, string> = {
  agentUnavailable: "Claude is not installed on this server or cannot run.",
  couldNotStart: "Claude could not be started.",
  timedOut: "Claude did not list its tools in time.",
  unreadable: "Claude's list of tools could not be read.",
};

/** A service agents may use as a whole, whatever it offers. */
export type AllowedService = Readonly<{ /** As the server keeps it. */ name: string; label: string; connected: boolean }>;

/** One connected service and which of its tools are allowed. */
export type ServiceView = Readonly<{
  name: string;
  label: string;
  tone: StatusTone;
  tools: readonly Readonly<{ name: string; label: string }>[];
  unusable: number;
  /** Every tool of it is allowed, also one it gets later. */
  whole: boolean;
}>;

/** The services as listed, and after them the allowed tools nobody offers
    now, so each of them can still be taken back. */
export function serviceViews(list: Pick<OutsideToolListResult, "services" | "allowed" | "allowedServices">): Readonly<{ services: readonly ServiceView[]; missing: readonly string[]; whole: readonly AllowedService[] }> {
  const allowed = list.allowedServices ?? [];
  const same = (service: Pick<OutsideToolServiceDto, "name">, name: string) => plainName(service.name) === plainName(name);
  const row = (service: OutsideToolServiceDto): ServiceView => {
    const status = STATUS[service.status] ?? STATUS.unknown;
    return {
      whole: allowed.some((name) => same(service, name)),
      name: cleanLine(service.name.replace(/^claude\.ai /, ""), 120) || "Unnamed service",
      label: status.label, tone: status.tone,
      tools: service.tools.map((name) => ({ name, label: toolParts(name).tool })),
      unusable: service.unusableToolCount ?? 0,
    };
  };
  const offered = new Set(list.services.flatMap((service) => service.tools));
  return {
    services: list.services.map(row), missing: list.allowed.filter((name) => !offered.has(name)),
    whole: allowed.map((name) => ({ name, label: cleanLine(name, 120) || "Unnamed service", connected: list.services.some((service) => same(service, name) && service.status === "connected") })),
  };
}

/** The account's own prefix and the way it is written say nothing. */
function plainName(service: string): string {
  return service.replace(/^claude\.ai /i, "").replace(/[\s_-]+/g, "").toLowerCase();
}
