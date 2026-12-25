import type { ContainerRuntimeDto, ProjectAgentDockerDto, ProjectEnvironmentAutomationAnswer, ProjectEnvironmentAutomationDto, ProjectRunCacheDto, ProjectRunEnvironmentDto, ProjectRunEnvironmentSetUpDto } from "@termloop/contract/current";

/** Where one Project's agents build and test, and how far the server is with
    preparing it. `automation` is absent where it prepares nothing. */
export type RunEnvironmentStatus = Readonly<{ configuration: ProjectRunEnvironmentDto; runtime: ContainerRuntimeDto; automation?: ProjectEnvironmentAutomationDto; /** The newest setup. */ setUp?: ProjectRunEnvironmentSetUpDto; /** Whether its jobs get a Docker of their own; absent on an older server. */ agentDocker?: ProjectAgentDockerDto; /** What is kept for its runs. */ cache?: ProjectRunCacheDto }>;

export type RunEnvironmentResult<T> = Readonly<{ ok: true; value: T }> | Readonly<{ ok: false; message: string }>;

/** What a Project's agents may do; a setting the server did not send is
    missing. */
export type AgentRules = Pick<ProjectRunEnvironmentDto, "protectedPaths" | "fixerAttemptsMax">;

/** Everyone reads it; the daemon refuses the rest for a read-only device. */
export interface RunEnvironmentPort {
  read(projectId: string): Promise<RunEnvironmentResult<RunEnvironmentStatus>>;
  /** Has the server prepare the Project anew. */
  retry(projectId: string, takeOver: boolean): Promise<RunEnvironmentResult<ProjectEnvironmentAutomationAnswer>>;
  /** Whether its jobs get a Docker of their own; the choice stays. */
  setAgentDocker(projectId: string, on: boolean): Promise<RunEnvironmentResult<ProjectAgentDockerDto>>;
  /** Saves `next`, unless the server no longer has `base`. */
  saveRules(projectId: string, base: AgentRules, next: AgentRules): Promise<RunEnvironmentResult<ProjectRunEnvironmentDto>>;
}

/** The server's bounds, repeated so the form can say them. */
export const AGENT_RULE_LIMITS = { fixerAttemptsMax: 5, protectedPaths: 100, protectedPathBytes: 200 } as const;

export const agentRules = ({ protectedPaths, fixerAttemptsMax }: ProjectRunEnvironmentDto): AgentRules => ({
  ...(protectedPaths ? { protectedPaths } : {}), ...(fixerAttemptsMax === undefined ? {} : { fixerAttemptsMax }),
});

/** The form's fields as typed; null when the server sent none, as an older
    one does. */
export type AgentRulesDraft = Readonly<{ /** One pattern per line. */ protectedPaths: string | null; fixerAttemptsMax: string | null }>;

export function agentRulesDraft({ protectedPaths, fixerAttemptsMax }: AgentRules): AgentRulesDraft {
  return { protectedPaths: protectedPaths?.join("\n") ?? null, fixerAttemptsMax: fixerAttemptsMax === undefined ? null : String(fixerAttemptsMax) };
}

/** What the draft would save, or what keeps it from being saved. A light
    check before anything is sent; the daemon validates strictly. */
export function agentRulesOf(draft: AgentRulesDraft): RunEnvironmentResult<AgentRules> {
  const rules: AgentRules = {};
  if (draft.protectedPaths !== null) {
    rules.protectedPaths = draft.protectedPaths.split("\n").map((line) => line.trim()).filter(Boolean);
    if (rules.protectedPaths.length > AGENT_RULE_LIMITS.protectedPaths) return { ok: false, message: `At most ${AGENT_RULE_LIMITS.protectedPaths} protected paths fit.` };
    if (rules.protectedPaths.some((path) => new TextEncoder().encode(path).length > AGENT_RULE_LIMITS.protectedPathBytes)) {
      return { ok: false, message: `A protected path can be at most ${AGENT_RULE_LIMITS.protectedPathBytes} bytes long.` };
    }
  }
  if (draft.fixerAttemptsMax !== null) {
    const typed = draft.fixerAttemptsMax.trim();
    if (!/^\d+$/.test(typed) || Number(typed) > AGENT_RULE_LIMITS.fixerAttemptsMax) return { ok: false, message: `Fix attempts: write a whole number from 0 to ${AGENT_RULE_LIMITS.fixerAttemptsMax}.` };
    rules.fixerAttemptsMax = Number(typed);
  }
  return { ok: true, value: rules };
}

export function sameAgentRules(left: AgentRules, right: AgentRules): boolean {
  return left.fixerAttemptsMax === right.fixerAttemptsMax && left.protectedPaths?.length === right.protectedPaths?.length
    && (left.protectedPaths ?? []).every((path, index) => path === right.protectedPaths?.[index]);
}
