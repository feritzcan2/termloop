import type { FlowScene } from "../model/flow-view.js";
import { FlowCanvas, type FlowPicking } from "./FlowCanvas.js";
import { FlowList } from "./FlowList.js";
import { useMediaQuery } from "./hooks.js";

/** Below this width a list is easier to read than a drawing. */
const PHONE = "(max-width: 700px)";

/** The workflow, as large as there is room for: connected nodes, or on a
    phone the same as a list. */
export function WorkflowFlow(props: FlowPicking & Readonly<{ scene: FlowScene; label: string; zoom: number | null; scale: React.RefObject<number> }>) {
  return useMediaQuery(PHONE) ? <FlowList {...props} /> : <FlowCanvas {...props} />;
}
