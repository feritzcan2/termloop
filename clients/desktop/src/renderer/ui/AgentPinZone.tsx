import { useDroppable } from "@dnd-kit/core";
import type { AgentPinEdge } from "../../layout/model.js";
import { useOptionalSidebarSessionDnd } from "./SidebarSessionDnd.js";

/// Shown at one end of the Agents rail only while a pinnable Agent is dragged.
export function AgentPinZone({ edge, pinnableSessionIds }: {
  edge: AgentPinEdge;
  pinnableSessionIds: ReadonlySet<string>;
}) {
  const dragged = useOptionalSidebarSessionDnd()?.draggedSession;
  return dragged && pinnableSessionIds.has(dragged.id) ? <PinDropTarget edge={edge} /> : null;
}

function PinDropTarget({ edge }: { edge: AgentPinEdge }) {
  const { setNodeRef } = useDroppable({ id: `agent-pin-zone:${edge}`, data: { kind: "agentPinZone", edge } });
  const over = useOptionalSidebarSessionDnd()?.pinDropEdge === edge;
  return <div ref={setNodeRef} className={`agent-pin-zone ${edge}${over ? " over" : ""}`} data-agent-pin-zone={edge}>
    {edge === "top" ? "Pin to top" : "Pin to bottom"}
  </div>;
}
