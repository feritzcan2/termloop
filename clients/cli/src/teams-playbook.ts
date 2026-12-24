import type { PlaybookChangePath, PlaybookMilestoneDraftDto, PlaybookPipelineDraftDto, PlaybookUpdateParams } from "@termloop/contract/current";

/// The Playbook document an admin keeps in a file: `playbook.update` without
/// the Project and the revisions, which the CLI reads from the daemon.
export type PlaybookDocument = Omit<PlaybookUpdateParams, "projectId" | "expectedPlaybookRevision" | "expectedRevision">;

/// The pilot flow: an agent reviews the pull request, the change reaches
/// `development`, an agent verifies it there, the change reaches `master`,
/// and an agent verifies it in production. Passing every step is "done".
export const EXAMPLE_PLAYBOOK: PlaybookDocument = {
  activePipelineName: "Pull request to production",
  milestones: [
    {
      id: "pr-review",
      title: "PR review",
      gate: "automatic",
      completeWhen:
        "The pull request's change has been reviewed at its current head commit: it does what its title and description say, follows the repository's existing conventions, adds or updates tests for changed behaviour, and has no defect that should block merging. Report a blocking defect as blocked with the file and reason.",
      whileWaiting: { mode: "off", instructions: "" },
      retryDelaySeconds: 600,
      approver: null,
      deterministicCheck: null,
      agentReport: "off",
    },
    {
      id: "merged-to-development",
      title: "Merged to development",
      gate: "automatic",
      completeWhen: "The change has reached the development branch.",
      whileWaiting: { mode: "off", instructions: "" },
      retryDelaySeconds: 300,
      approver: null,
      deterministicCheck: { kind: "changeReachedBranch", baseBranch: "development" },
      agentReport: "off",
    },
    {
      id: "verified-on-dev",
      title: "Verified on dev",
      gate: "automatic",
      completeWhen:
        "The development environment runs a build that contains this change, and the behaviour the pull request describes has been observed working there (for example through its health endpoint, logs, or the feature itself). Name the evidence you checked.",
      whileWaiting: { mode: "off", instructions: "" },
      retryDelaySeconds: 900,
      approver: null,
      deterministicCheck: null,
      agentReport: "off",
    },
    {
      id: "merged-to-master",
      title: "Merged to master",
      gate: "automatic",
      completeWhen: "The change has reached the master branch.",
      whileWaiting: { mode: "off", instructions: "" },
      retryDelaySeconds: 600,
      approver: null,
      deterministicCheck: { kind: "changeReachedBranch", baseBranch: "master" },
      agentReport: "off",
    },
    {
      id: "verified-in-production",
      title: "Verified in production",
      gate: "automatic",
      completeWhen:
        "The production environment runs a build that contains this change, and the behaviour the pull request describes has been observed working there without new errors attributable to it. Name the evidence you checked.",
      whileWaiting: { mode: "off", instructions: "" },
      retryDelaySeconds: 1800,
      approver: null,
      deterministicCheck: null,
      agentReport: "off",
    },
  ],
  savedPipelines: [],
};

const MILESTONE_KEYS = [
  "id", "title", "gate", "completeWhen", "whileWaiting", "retryDelaySeconds", "approver", "deterministicCheck",
  "agentReport", "rewind", "restartOnNewPullRequest", "keepWatching", "evaluatorModels", "teamAgentId", "fixerTeamAgentId", "activeHours", "onEnter", "stewardDelivery", "checkId", "onYes", "onNo", "onYesActions", "onNoActions",
] as const;

/// Reads a Playbook file: either a document like `EXAMPLE_PLAYBOOK`, or the
/// output of `playbook show --json`. Read-only fields the daemon adds (such as
/// `routineId` and `revision`) are dropped so a shown Playbook applies again.
export function playbookDocumentFrom(text: string): PlaybookDocument {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch (error) {
    throw new Error(`the Playbook file is not JSON: ${error instanceof Error ? error.message : String(error)}`);
  }
  const root = isRecord(parsed) && isRecord(parsed.playbook) ? parsed.playbook : parsed;
  if (!isRecord(root)) throw new Error("the Playbook file must hold a JSON object");
  if (!Array.isArray(root.milestones)) throw new Error("the Playbook file needs a \"milestones\" list");
  const document: PlaybookDocument = {
    activePipelineName: typeof root.activePipelineName === "string" ? root.activePipelineName : "Pipeline",
    milestones: root.milestones.map(milestoneDraft),
    savedPipelines: Array.isArray(root.savedPipelines)
      ? root.savedPipelines.map((pipeline): PlaybookPipelineDraftDto => ({
        name: isRecord(pipeline) && typeof pipeline.name === "string" ? pipeline.name : "",
        milestones: isRecord(pipeline) && Array.isArray(pipeline.milestones) ? pipeline.milestones.map(milestoneDraft) : [],
      }))
      : [],
  };
  if ("activeHours" in root) document.activeHours = root.activeHours as NonNullable<PlaybookDocument["activeHours"]> | null;
  if ("watches" in root) document.watches = root.watches as NonNullable<PlaybookDocument["watches"]>;
  if ("maxStepEntries" in root) document.maxStepEntries = root.maxStepEntries as number | null;
  if ("changePath" in root) document.changePath = root.changePath as NonNullable<PlaybookDocument["changePath"]> | null;
  // On a Teams server no line waits for another, unless the file says so.
  document.independentLines = "independentLines" in root ? root.independentLines as boolean : true;
  return document;
}

function milestoneDraft(value: unknown): PlaybookMilestoneDraftDto {
  const source = isRecord(value) ? value : {};
  const draft: Record<string, unknown> = { approver: null, deterministicCheck: null };
  for (const key of MILESTONE_KEYS) if (key in source) draft[key] = source[key];
  return draft as unknown as PlaybookMilestoneDraftDto;
}

/// How a change gets from one tracked branch to the next, in words.
export const CHANGE_PATHS: Record<PlaybookChangePath, string> = {
  singleBranch: "a change is done with its own merge",
  releasePullRequest: "a release pull request carries many changes to the next branch",
  pullRequestPerChange: "each change has its own pull request to the next branch",
  directMerge: "one branch is merged into the next without a pull request",
};

/// Names the rules a Playbook document breaks, as far as the CLI can tell
/// from the document alone. Used only to explain a daemon refusal: the daemon
/// stays the authority, and an empty list means no local cause was found.
export function playbookProblems(document: PlaybookDocument): string[] {
  const problems: string[] = [];
  const pipelineNames = [document.activePipelineName, ...document.savedPipelines.map((pipeline) => pipeline.name)];
  for (const name of pipelineNames) {
    if (typeof name !== "string" || !name.trim() || bytes(name) > 120 || hasControl(name)) problems.push(`pipeline name ${JSON.stringify(name)} must be 1-120 bytes of text`);
  }
  if (new Set(pipelineNames).size !== pipelineNames.length) problems.push("pipeline names must be unique (the active one and every saved one)");
  if (document.savedPipelines.length > 16) problems.push("at most 16 saved pipelines");
  const entries: unknown = document.maxStepEntries;
  if (entries !== undefined && entries !== null && !(typeof entries === "number" && Number.isInteger(entries) && entries >= 1 && entries <= 10)) problems.push("maxStepEntries must be a whole number from 1 to 10");
  const path: unknown = document.changePath;
  if (path !== undefined && path !== null && !(typeof path === "string" && Object.hasOwn(CHANGE_PATHS, path))) problems.push(`changePath must be one of ${Object.keys(CHANGE_PATHS).join(", ")}`);
  const independent: unknown = document.independentLines;
  if (independent !== undefined && typeof independent !== "boolean") problems.push("independentLines must be true or false");
  const pipelines = [
    { label: "", milestones: document.milestones },
    ...document.savedPipelines.map((pipeline) => ({ label: `saved pipeline ${JSON.stringify(pipeline.name)}: `, milestones: pipeline.milestones })),
  ];
  for (const { label, milestones } of pipelines) {
    if (milestones.length > 24) problems.push(`${label}at most 24 steps`);
    const seen = new Set<string>();
    milestones.forEach((milestone, index) => {
      const step = `${label}step ${index + 1}${typeof milestone.id === "string" ? ` (${milestone.id})` : ""}`;
      for (const problem of exitProblems(milestone, milestones)) problems.push(`${step}: ${problem}`);
      for (const problem of actionProblems(milestone)) problems.push(`${step}: ${problem}`);
      for (const problem of milestoneProblems(milestone, milestones.slice(0, index))) problems.push(`${step}: ${problem}`);
      if (typeof milestone.id === "string") {
        if (seen.has(milestone.id)) problems.push(`${step}: id is used by an earlier step`);
        seen.add(milestone.id);
      }
    });
  }
  return problems;
}

const GATES = ["automatic", "human"];
const MODES = ["off", "ask", "auto"];
const REPORTS = ["off", "signal", "trusted"];
const CHECKS = ["pullRequestOpen", "pullRequestChecksPassing", "pullRequestMerged", "branchCommitted", "changeReachedBranch"];

/// The shape and the target of a step's exits. Whether every step can be
/// reached and leads to done is the daemon's own check, which names the step.
function exitProblems(milestone: PlaybookMilestoneDraftDto, milestones: PlaybookMilestoneDraftDto[]): string[] {
  const problems: string[] = [];
  for (const [field, kinds] of [["onYes", ["next", "goTo", "done"]], ["onNo", ["stay", "goTo", "stop"]]] as const) {
    const exit = (milestone as unknown as Record<string, unknown>)[field];
    if (exit === undefined) continue;
    if (!isRecord(exit) || !(kinds as readonly string[]).includes(exit.kind as string)) {
      problems.push(`${field}.kind must be one of ${kinds.join(", ")}`);
    } else if (exit.kind !== "goTo") {
      if (exit.milestoneId !== undefined) problems.push(`${field}.milestoneId belongs to kind "goTo" only`);
    } else if (exit.milestoneId === milestone.id) {
      problems.push(`${field} leads to its own step`);
    } else if (!milestones.some((step) => step.id === exit.milestoneId)) {
      problems.push(`${field}.milestoneId must name a step of the same pipeline`);
    }
  }
  return problems;
}

/// What a step does once answered. The comment's placeholders are the
/// daemon's `playbook_action.rs`.
function actionProblems(milestone: PlaybookMilestoneDraftDto): string[] {
  const problems: string[] = [];
  for (const field of ["onYesActions", "onNoActions"] as const) {
    const actions: unknown = milestone[field];
    if (actions === undefined) continue;
    if (!Array.isArray(actions)) {
      problems.push(`${field} must be a list`);
      continue;
    }
    for (const kind of ["comment", "agent", "pullRequest"]) {
      if (actions.filter((action) => isRecord(action) && action.kind === kind).length > 1) problems.push(`${field}: only one ${kind === "agent" ? "agent action" : kind === "pullRequest" ? "pull request" : "comment"} per answer is possible`);
    }
    for (const action of actions as unknown[]) {
      if (isRecord(action) && action.kind === "agent") {
        problems.push(...agentActionProblems(field, action));
      } else if (isRecord(action) && action.kind === "pullRequest") {
        problems.push(...pullRequestActionProblems(field, action));
      } else if (!isRecord(action) || action.kind !== "comment") {
        problems.push(`${field}.kind must be "comment", "agent" or "pullRequest"${isRecord(action) && action.kind === "fix" ? "; a fix is the step's fixerTeamAgentId" : ""}`);
      } else if (typeof action.text !== "string" || !action.text.trim() || bytes(action.text) > 2_048) {
        problems.push(`${field}.text must be 1-2048 bytes of text`);
      } else if (action.text.replace(/\{\{(?:step|answer)\}\}/g, "").includes("{{")) {
        problems.push(`${field}.text can only fill in {{step}} and {{answer}}`);
      }
    }
  }
  return problems;
}

function namedActionProblems(field: string, action: Record<string, unknown>): string[] {
  const problems: string[] = [];
  if (typeof action.name !== "string" || !action.name.trim()) problems.push(`${field}.name must be text`);
  if (typeof action.instructions !== "string" || !action.instructions.trim() || bytes(action.instructions) > 4_096) problems.push(`${field}.instructions must be 1-4096 bytes of text`);
  return problems;
}

/// The daemon also refuses an agent that may not write or answers the step.
function pullRequestActionProblems(field: string, action: Record<string, unknown>): string[] {
  const problems = namedActionProblems(field, action);
  if (typeof action.teamAgentId !== "string" || !action.teamAgentId) problems.push(`${field}.teamAgentId must name the Team agent that writes`);
  if (typeof action.waits !== "boolean") problems.push(`${field}.waits must be true (the change waits until it is merged) or false`);
  return problems;
}

/// The daemon also refuses a tool an admin has not allowed.
function agentActionProblems(field: string, action: Record<string, unknown>): string[] {
  const problems = namedActionProblems(field, action);
  if (!Array.isArray(action.tools) || !action.tools.length || !action.tools.every((tool) => typeof tool === "string" && tool.startsWith("mcp__"))) {
    problems.push(`${field}.tools must name at least one outside tool, such as "mcp__<service>__<tool>"`);
  }
  return problems;
}

function milestoneProblems(milestone: PlaybookMilestoneDraftDto, earlier: PlaybookMilestoneDraftDto[]): string[] {
  const problems: string[] = [];
  const m = milestone as unknown as Record<string, unknown>;
  if (typeof m.id !== "string" || !/^[A-Za-z0-9_-]{1,64}$/.test(m.id)) problems.push("id must be 1-64 letters, digits, '-' or '_'");
  if (typeof m.title !== "string" || !m.title.trim() || bytes(m.title) > 120 || hasControl(m.title)) problems.push("title must be 1-120 bytes of single-line text");
  if (!GATES.includes(m.gate as string)) problems.push("gate must be \"automatic\" or \"human\"");
  if (typeof m.completeWhen !== "string") problems.push("completeWhen must be text");
  const delay = m.retryDelaySeconds;
  if (typeof delay !== "number" || !Number.isInteger(delay) || delay < 60 || delay > 86_400) problems.push("retryDelaySeconds must be a whole number from 60 to 86400");
  const waiting = m.whileWaiting;
  if (!isRecord(waiting) || !MODES.includes(waiting.mode as string) || typeof waiting.instructions !== "string") {
    problems.push("whileWaiting must be {\"mode\": \"off\"|\"ask\"|\"auto\", \"instructions\": text}");
  } else if (waiting.mode !== "off" && !waiting.instructions.trim()) {
    problems.push("whileWaiting.mode other than \"off\" needs instructions");
  } else if (waiting.instructions && !waiting.instructions.trim()) {
    problems.push("whileWaiting.instructions must be empty or real text");
  }
  if (m.gate === "human") {
    if (typeof m.approver !== "string" || !m.approver.trim()) problems.push("a human gate needs an approver");
    if (m.deterministicCheck) problems.push("a human gate cannot carry a deterministicCheck");
    if (m.agentReport === "trusted") problems.push("a human gate cannot trust an agent report");
    if (m.rewind) problems.push("a human gate cannot rewind");
    if (m.restartOnNewPullRequest) problems.push("a human gate cannot restart on a new pull request");
    if (m.keepWatching) problems.push("a human gate cannot keep watching the pull request");
  } else if (m.gate === "automatic" && m.approver !== null && m.approver !== undefined) {
    problems.push("an automatic gate has no approver (use null)");
  }
  if (m.keepWatching !== undefined && typeof m.keepWatching !== "boolean") problems.push("keepWatching must be true or false");
  if (m.agentReport !== undefined && !REPORTS.includes(m.agentReport as string)) problems.push("agentReport must be \"off\", \"signal\" or \"trusted\"");
  const check = m.deterministicCheck;
  if (check !== null && check !== undefined) {
    if (!isRecord(check) || !CHECKS.includes(check.kind as string)) {
      problems.push(`deterministicCheck.kind must be one of ${CHECKS.join(", ")}`);
    } else {
      const base = check.baseBranch;
      if (check.kind === "changeReachedBranch" && (base === null || base === undefined)) problems.push("changeReachedBranch needs a baseBranch");
      if (check.kind === "branchCommitted" && base !== null && base !== undefined) problems.push("branchCommitted takes no baseBranch");
      if (base !== null && base !== undefined && (typeof base !== "string" || !base || bytes(base) > 255 || /[\s\p{Cc}]/u.test(base))) problems.push("deterministicCheck.baseBranch must be a branch name without spaces");
    }
  }
  const rewind = m.rewind;
  if (rewind !== null && rewind !== undefined) {
    if (!isRecord(rewind) || typeof rewind.toMilestoneId !== "string" || typeof rewind.when !== "string" || !rewind.when.trim() || typeof rewind.maxTimes !== "number" || rewind.maxTimes < 1 || rewind.maxTimes > 10) {
      problems.push("rewind must be {\"toMilestoneId\", \"when\": text, \"maxTimes\": 1-10}");
    } else if (!earlier.some((step) => step.id === rewind.toMilestoneId)) {
      problems.push("rewind.toMilestoneId must name an earlier step");
    }
  }
  return problems;
}

function bytes(value: string): number {
  return new TextEncoder().encode(value).byteLength;
}

function hasControl(value: string): boolean {
  return /\p{Cc}/u.test(value);
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
