import type { AgentPinAnchor, AgentPinEdge, AgentPinsLayout } from "../../layout/model.js";

export const NO_AGENT_PINS: AgentPinsLayout = { top: [], bottom: [] };

export function pinAgent(
  pins: AgentPinsLayout,
  sessionId: string,
  edge: AgentPinEdge,
  anchor?: AgentPinAnchor,
): AgentPinsLayout {
  /// Dropped beside itself, an Agent keeps the place it already has.
  if (anchor?.sessionId === sessionId && pins[edge].includes(sessionId)) return pins;
  const next = unpinAgents(pins, new Set([sessionId]));
  const order = [...next[edge]];
  const anchorIndex = anchor ? order.indexOf(anchor.sessionId) : -1;
  const index = anchorIndex >= 0
    ? anchorIndex + (anchor!.placement === "after" ? 1 : 0)
    : edge === "top" ? 0 : order.length;
  order.splice(index, 0, sessionId);
  return { ...next, [edge]: order };
}

export function unpinAgents(pins: AgentPinsLayout, sessionIds: ReadonlySet<string>): AgentPinsLayout {
  return filterAgentPins(pins, (sessionId) => !sessionIds.has(sessionId));
}

export function filterAgentPins(pins: AgentPinsLayout, keep: (sessionId: string) => boolean): AgentPinsLayout {
  return { top: pins.top.filter(keep), bottom: pins.bottom.filter(keep) };
}

export function agentPinsEqual(left: AgentPinsLayout, right: AgentPinsLayout): boolean {
  const same = (a: readonly string[], b: readonly string[]) =>
    a.length === b.length && a.every((value, index) => value === b[index]);
  return same(left.top, right.top) && same(left.bottom, right.bottom);
}

export function withProjectAgentPins(
  pinsByProject: Readonly<Record<string, AgentPinsLayout>>,
  projectId: string,
  pins: AgentPinsLayout,
): Record<string, AgentPinsLayout> {
  const next = { ...pinsByProject };
  if (pins.top.length + pins.bottom.length > 0) next[projectId] = pins;
  else delete next[projectId];
  return next;
}
