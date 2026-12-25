import type { PlaybookStepActionDto, TeamAgentPermission } from "@termloop/contract/current";

/** How far an agent gets with the code of a change: what its card says at the
    same place on every one. */
export type Reach = Readonly<{ glyph: "read" | "run" | "write" | "pullRequest" | "none"; text: string; /** On hover. */ detail: string }>;

/** Where the Project's agents build and test; null while that is not known. */
export type ReachPlace = Readonly<{ enabled: boolean; /** Each job gets a Docker of its own. */ ownDocker: boolean }> | null;

const READS: Reach = { glyph: "read", text: "Only reads code", detail: "Reads the code and the CI results. It runs nothing and changes nothing." };
const UNREADY: Reach = { ...READS, detail: "It may run code, but this Project has nowhere prepared for that." };
const NO_CODE: Reach = { glyph: "none", text: "Does not see the code", detail: "Works only with the outside services it may use." };
const WITH_GIT: Reach = { glyph: "pullRequest", text: "Reads code, uses GitHub", detail: "Has a copy of the code and may act on GitHub, such as approve or comment. It runs none of the code." };

const inDocker = (glyph: Reach["glyph"], text: string, does: string, place: ReachPlace): Reach => ({
  glyph, text, detail: `${does} in a container that is removed afterwards.${place?.ownDocker ? " It can start containers of its own there." : ""}`,
});

/** Of the agent that answers a step. */
export function answeringReach(permission: TeamAgentPermission | undefined, place: ReachPlace): Reach {
  if (permission !== "run") return READS;
  if (!place) return { glyph: "run", text: "May run code in Docker", detail: "It runs code where the Project is prepared for that." };
  return place.enabled ? inDocker("run", "Runs code in Docker", "Builds and tests", place) : UNREADY;
}

/** Of one that writes: a fixer, or what opens a pull request. It waits rather
    than work anywhere else. */
export const writingReach = (place: ReachPlace): Reach => inDocker("write", "Changes code in Docker", "Changes, builds and tests the code", place);

/** Of what is done after an answer; null for what TermLoop does itself. */
export function actionReach(action: Pick<PlaybookStepActionDto, "kind" | "repository">, place: ReachPlace): Reach | null {
  return action.kind === "pullRequest" ? writingReach(place) : action.kind === "agent" ? action.repository ? WITH_GIT : NO_CODE : null;
}
