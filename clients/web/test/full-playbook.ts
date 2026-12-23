import type { PlaybookDto, PlaybookMilestoneDto } from "@termloop/contract/current";

/** A step with every field the contract has. */
export const FULL_STEP: Required<PlaybookMilestoneDto> = {
  id: "verify", title: "Verify", gate: "automatic", routineId: "routine-verify", retryDelaySeconds: 900, completeWhen: "It works.",
  whileWaiting: { mode: "ask", instructions: "Ask the author." }, approver: null, deterministicCheck: null, agentReport: "signal",
  rewind: { toMilestoneId: "pr-review", when: "A defect was found.", maxTimes: 2 }, restartOnNewPullRequest: true, keepWatching: true,
  teamAgentId: "pr-reviewer", fixerTeamAgentId: "agent-code-fixer", evaluatorModels: { codexModel: null, claudeModel: "opus" },
  activeHours: { startMinute: 540, endMinute: 1_080, timeZone: "Europe/Istanbul", weekdays: ["monday"] },
  onEnter: { delaySeconds: 30, instruction: "Say hello." }, stewardDelivery: "everyCheck", checkId: "check-1",
  onYes: { kind: "done" }, onNo: { kind: "goTo", milestoneId: "pr-review" },
  onYesActions: [{ kind: "comment", text: "{{step}} is done." }], onNoActions: [{ kind: "comment", text: "Please look." }],
};
export const CHECK_STEP: PlaybookMilestoneDto = { ...FULL_STEP, id: "merged", title: "Merged", routineId: "routine-merged", rewind: null, activeHours: null, evaluatorModels: null, deterministicCheck: { kind: "pullRequestMerged", baseBranch: "main" } };
export const FULL: Required<PlaybookDto> = {
  projectId: "p", revision: 6, activePipelineName: "Ship", updatedAtEpochMs: 1_800_000_000_000,
  milestones: [{ ...FULL_STEP, id: "pr-review", routineId: "routine-review", rewind: null }, CHECK_STEP, FULL_STEP],
  savedPipelines: [{ name: "Old", milestones: [FULL_STEP] }],
  activeHours: { startMinute: 0, endMinute: 60, timeZone: "UTC", weekdays: null },
  watches: [{ id: "w", title: "Build", command: "make status" }],
  maxStepEntries: 5,
};
