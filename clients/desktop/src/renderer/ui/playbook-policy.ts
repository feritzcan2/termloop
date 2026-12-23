import type {
  ErrorCode,
  GitHostProvider,
  PlaybookActiveHoursDto,
  PlaybookWeekday,
  PlaybookAgentReportPolicy,
  PlaybookDeterministicCheckDto,
  PlaybookDeterministicCheckKind,
  PlaybookDeterministicFallbackReason,
  PlaybookDto,
  PlaybookGateKind,
  PlaybookGetResult,
  PlaybookMilestoneDto,
  PlaybookMilestoneDraftDto,
  PlaybookPipelineDraftDto,
  PlaybookStepEvaluatorModelsDto,
  PlaybookStewardDelivery,
  PlaybookUpdateParams,
  PlaybookUpdateResult,
} from "@termloop/contract/current";

/* The Playbook is the user's one advisory delivery-policy document per
   Project. Since the sidebar rail became the one place the pipeline is seen
   and minimally adjusted, this module holds the React-free policy: editor
   shapes, validation, templates, and the exact atomic Save translation. The
   heavy editing itself belongs to the Playbook Builder agent, not to a form. */

/** Structural mirror of the desktop bridge's typed-call result; ui/ cannot
    import transport, so the shape is declared here and satisfied by it. */
export type PlaybookUpdateOutcome =
  | { ok: true; result: PlaybookUpdateResult }
  | { ok: false; code: ErrorCode | undefined; message: string };

export const PLAYBOOK_MILESTONES_MAX = 24;
export const PLAYBOOK_ENTRY_ID_MAX_BYTES = 64;
export const PLAYBOOK_TITLE_MAX_BYTES = 120;
export const PLAYBOOK_CHECK_INSTRUCTIONS_MAX_BYTES = 9216;
export const PLAYBOOK_APPROVER_MAX_BYTES = 120;
export const PLAYBOOK_PIPELINE_NAME_MAX_BYTES = 120;
export const PLAYBOOK_SAVED_PIPELINES_MAX = 16;
export const PLAYBOOK_RETRY_DELAY_MIN_SECONDS = 60;
export const PLAYBOOK_RETRY_DELAY_MAX_SECONDS = 86400;
export const PLAYBOOK_DEFAULT_RETRY_DELAY_SECONDS = 600;
export const PLAYBOOK_BASE_BRANCH_MAX_BYTES = 255;

/** The recheck delays offered in place; any other stored value is kept and
    shown alongside them. */
export const PLAYBOOK_RETRY_CHOICES_SECONDS = [300, 600, 1800, 3600, 14_400, 86_400];

export function playbookRetryChoiceLabel(seconds: number): string {
  if (seconds % 3600 === 0) return `${seconds / 3600}h`;
  return `${Math.round(seconds / 60)}m`;
}

/** The recheck values a step's inline select offers: the standard choices,
    plus the stored value when it is not one of them — an existing policy is
    shown, never silently rounded to the nearest offer. */
export function playbookRetryChoices(retryDelaySeconds: number): number[] {
  return PLAYBOOK_RETRY_CHOICES_SECONDS.includes(retryDelaySeconds)
    ? PLAYBOOK_RETRY_CHOICES_SECONDS
    : [...PLAYBOOK_RETRY_CHOICES_SECONDS, retryDelaySeconds].sort((left, right) => left - right);
}

export function playbookRelativeMinutes(milliseconds: number): string {
  const minutes = Math.max(1, Math.round(milliseconds / 60_000));
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.round(minutes / 60);
  return hours < 24 ? `${hours}h` : `${Math.round(hours / 24)}d`;
}

/** A station on the board before it is complete: every step names the Routine
    that checks it, and `null` is the honest "not picked yet" the wire type
    cannot express. */
export type PlaybookMilestoneDraft = Omit<PlaybookMilestoneDto, "routineId"> & {
  routineId: string | null;
};

export type PlaybookPipelineEditorDraft = {
  name: string;
  milestones: PlaybookMilestoneDraft[];
};

export type PlaybookDraft = {
  /** Which of the Project's pipelines the board is showing. */
  activePipelineName: string;
  milestones: PlaybookMilestoneDraft[];
  /** The Project's other pipelines, kept whole. Switching parks the active one
      here rather than discarding it, so every path stays reachable. */
  savedPipelines: PlaybookPipelineEditorDraft[];
  /** The hours every step is checked in. Undefined leaves the saved window
      as it is; null checks around the clock. */
  activeHours?: PlaybookActiveHoursDto | null;
};

export const PLAYBOOK_DEFAULT_AGENT_REPORT: PlaybookAgentReportPolicy = "signal";
export const PLAYBOOK_AGENT_REPORT_POLICIES: readonly PlaybookAgentReportPolicy[] = ["off", "signal", "trusted"];

const ENTRY_ID_PATTERN = /^[A-Za-z0-9_-]{1,64}$/;
// Mirrors Rust `char::is_control`: C0 controls, DEL, and C1 controls.
const CONTROL_CHARACTERS = /[\u0000-\u001f\u007f-\u009f]/;
const CONTROL_CHARACTERS_EXCEPT_NEWLINE = /[\u0000-\u0009\u000b-\u001f\u007f-\u009f]/;

export function utf8ByteLength(value: string): number {
  return new TextEncoder().encode(value).length;
}

function requiredTextIssues(value: string, maxBytes: number, field: string): string[] {
  const issues: string[] = [];
  if (!value.trim()) issues.push(`${field} is required.`);
  if (utf8ByteLength(value) > maxBytes) issues.push(`${field} is too long (max ${maxBytes} bytes).`);
  if (CONTROL_CHARACTERS.test(value)) issues.push(`${field} must be a single line without control characters.`);
  return issues;
}

function multilineInstructionIssues(value: string, field: string, required: boolean): string[] {
  const issues: string[] = [];
  if (required && !value.trim()) issues.push(`${field} is required.`);
  if (utf8ByteLength(value) > PLAYBOOK_CHECK_INSTRUCTIONS_MAX_BYTES) {
    issues.push(`${field} is too long (max ${PLAYBOOK_CHECK_INSTRUCTIONS_MAX_BYTES} bytes).`);
  }
  if (!required && value !== "" && !value.trim()) issues.push(`${field} cannot be only whitespace.`);
  if (CONTROL_CHARACTERS_EXCEPT_NEWLINE.test(value)) {
    issues.push(`${field} allows line breaks but no other control characters.`);
  }
  return issues;
}

function entryIdIssues(id: string): string[] {
  return ENTRY_ID_PATTERN.test(id) ? [] : ["ID must be 1–64 letters, digits, - or _."];
}

export type PlaybookMilestoneFieldIssues = Readonly<{
  id: readonly string[];
  title: readonly string[];
  completeWhen: readonly string[];
  retry: readonly string[];
  gate: readonly string[];
  approver: readonly string[];
  instructions: readonly string[];
  check: readonly string[];
}>;

export function playbookMilestoneFieldIssues(
  milestone: PlaybookMilestoneDraft,
): PlaybookMilestoneFieldIssues {
  const retry: string[] = [];
  // A step with no Routine is not a mistake: saving provisions one for it.
  if (milestone.retryDelaySeconds < PLAYBOOK_RETRY_DELAY_MIN_SECONDS
    || milestone.retryDelaySeconds > PLAYBOOK_RETRY_DELAY_MAX_SECONDS) {
    retry.push("Check again between 1 minute and 24 hours.");
  }
  const gate: string[] = [];
  let approver: string[] = [];
  const instructions = multilineInstructionIssues(
    milestone.whileWaiting.instructions,
    "While-waiting instructions",
    milestone.whileWaiting.mode !== "off",
  );
  const check: string[] = [];
  const deterministicCheck = milestone.deterministicCheck ?? null;
  if (deterministicCheck !== null) {
    if (milestone.gate === "human") check.push("A human gate waits for its approver and cannot use a pull request check.");
    if (deterministicCheck.baseBranch !== null && !playbookCheckTakesBaseBranch(deterministicCheck.kind)) {
      check.push("A commit check counts from the Task branch's own base and takes no base branch.");
    } else if (deterministicCheck.baseBranch !== null) {
      check.push(...requiredTextIssues(deterministicCheck.baseBranch, PLAYBOOK_BASE_BRANCH_MAX_BYTES, "Base branch"));
      if (deterministicCheck.baseBranch.trim() && /\s/u.test(deterministicCheck.baseBranch)) check.push("Base branch cannot contain spaces.");
    }
  }
  if (milestone.gate === "human" && milestone.agentReport === "trusted") {
    gate.push("A human gate waits for its approver, so it cannot trust a Task Agent report.");
  }
  if (milestone.gate === "human" && milestone.restartOnNewPullRequest) {
    gate.push("A human gate cannot restart its Task on a new pull request.");
  }
  if (milestone.gate === "human" && milestone.keepWatching) {
    gate.push("A human gate cannot keep watching the pull request.");
  }
  if (milestone.gate === "human") {
    if (milestone.approver === null) approver = ["A human gate names its approver."];
    else approver = requiredTextIssues(milestone.approver, PLAYBOOK_APPROVER_MAX_BYTES, "Approver");
  } else if (milestone.approver !== null) {
    gate.push("An automatic milestone cannot have an approver.");
  }
  return {
    id: entryIdIssues(milestone.id),
    title: requiredTextIssues(milestone.title, PLAYBOOK_TITLE_MAX_BYTES, "Title"),
    completeWhen: multilineInstructionIssues(milestone.completeWhen, "Completion rule", true),
    retry,
    gate,
    approver,
    instructions,
    check,
  };
}

export function playbookMilestoneIssues(milestone: PlaybookMilestoneDraft): string[] {
  const issues = playbookMilestoneFieldIssues(milestone);
  return [
    ...issues.id,
    ...issues.title,
    ...issues.completeWhen,
    ...issues.retry,
    ...issues.gate,
    ...issues.approver,
    ...issues.instructions,
    ...issues.check,
  ];
}

export function playbookDraftIssues(draft: PlaybookDraft): string[] {
  const issues: string[] = [];
  const pipelines = [
    { name: draft.activePipelineName, milestones: draft.milestones },
    ...draft.savedPipelines,
  ];
  if (draft.savedPipelines.length > PLAYBOOK_SAVED_PIPELINES_MAX) {
    issues.push(`Keep at most ${PLAYBOOK_SAVED_PIPELINES_MAX} other pipelines.`);
  }
  const names = pipelines.map((pipeline) => pipeline.name);
  if (new Set(names).size !== names.length) issues.push("Every pipeline needs a unique name.");
  for (const pipeline of pipelines) {
    issues.push(...requiredTextIssues(
      pipeline.name,
      PLAYBOOK_PIPELINE_NAME_MAX_BYTES,
      "Pipeline name",
    ));
    if (pipeline.milestones.length > PLAYBOOK_MILESTONES_MAX) {
      issues.push(`At most ${PLAYBOOK_MILESTONES_MAX} milestones in ${pipeline.name || "a pipeline"}.`);
    }
    if (new Set(pipeline.milestones.map((milestone) => milestone.id)).size !== pipeline.milestones.length) {
      issues.push("Milestone IDs must be unique.");
    }
  }
  return issues;
}

export function playbookDraftIsValid(draft: PlaybookDraft): boolean {
  return playbookDraftIssues(draft).length === 0
    && playbookAllMilestones(draft)
      .every((milestone) => playbookMilestoneIssues(milestone).length === 0);
}

/** A milestone written before deterministic checks existed — or relayed from a
    Builder conversation that never mentions them — carries no check at all.
    That is the agent Routine, so it reads as `null`, never as a guess. One
    written before Task Agent reports existed takes the daemon's default. */
export function normalizePlaybookMilestone<T extends {
  deterministicCheck: PlaybookDeterministicCheckDto | null;
  agentReport: PlaybookAgentReportPolicy;
}>(
  milestone: Omit<T, "deterministicCheck" | "agentReport"> & {
    deterministicCheck?: PlaybookDeterministicCheckDto | null | undefined;
    agentReport?: PlaybookAgentReportPolicy | undefined;
  },
): T {
  const check = milestone.deterministicCheck ?? null;
  return {
    ...milestone,
    deterministicCheck: check === null ? null : { kind: check.kind, baseBranch: check.baseBranch ?? null },
    agentReport: milestone.agentReport ?? PLAYBOOK_DEFAULT_AGENT_REPORT,
  } as T;
}

/** Copies the saved flat document into independently editable local state. */
export function playbookDraftFromDto(playbook: PlaybookDto | null): PlaybookDraft {
  const milestoneDraft = (milestone: PlaybookMilestoneDto): PlaybookMilestoneDraft => normalizePlaybookMilestone<PlaybookMilestoneDraft>(milestone);
  return {
    activePipelineName: playbook?.activePipelineName ?? "",
    ...(playbook ? { activeHours: playbook.activeHours ?? null } : {}),
    milestones: playbook?.milestones.map(milestoneDraft) ?? [],
    savedPipelines: playbook?.savedPipelines.map((pipeline) => ({
      ...pipeline,
      milestones: pipeline.milestones.map(milestoneDraft),
    })) ?? [],
  };
}

/** Every stage the Project holds, in whichever pipeline. The rail shows one
    pipeline at a time; the Routines behind all of them stay alive. */
export function playbookAllMilestones(draft: PlaybookDraft): PlaybookMilestoneDraft[] {
  return [
    ...draft.milestones,
    ...draft.savedPipelines.flatMap((pipeline) => pipeline.milestones),
  ];
}

/** Parks the active pipeline and brings a kept one out. Nothing is lost:
    the two simply change places, and a pipeline with no stages is not worth
    keeping a slot for. */
export function switchToSavedPipeline(draft: PlaybookDraft, name: string): PlaybookDraft | undefined {
  const target = draft.savedPipelines.find((pipeline) => pipeline.name === name);
  if (!target) return undefined;
  return {
    ...draft,
    activePipelineName: target.name,
    milestones: target.milestones.map((milestone) => ({ ...milestone })),
    savedPipelines: [
      ...draft.savedPipelines.filter((pipeline) => pipeline.name !== name),
      ...parkedPipeline(draft),
    ],
  };
}

/** Whether the board is already running this template.

    A pipeline is either the one in use or one of the kept ones, so a board
    running this template has nowhere to be parked; switching to what is already
    on screen is not an operation. The name alone does not settle it. A board
    left empty — every stage removed — still
    carries the name it was given, and that is precisely the board a user
    rebuilds by adopting the template again. */
export function boardAlreadyRuns(draft: PlaybookDraft, template: PlaybookTemplate): boolean {
  return draft.activePipelineName === template.name && draft.milestones.length > 0;
}

/** Puts a template on the board, parking whatever was there. A pipeline the
    Project already keeps under that name is switched to instead — adopting it
    twice would only mint a second set of Routines for the same stages. */
export function adoptTemplateInto(
  draft: PlaybookDraft,
  template: PlaybookTemplate,
): PlaybookDraft | undefined {
  if (boardAlreadyRuns(draft, template)) return undefined;
  const switched = switchToSavedPipeline(draft, template.name);
  if (switched) return switched;
  const filled = playbookTemplateDraft(template);
  return {
    ...draft,
    activePipelineName: template.name,
    milestones: filled.milestones,
    savedPipelines: [
      ...draft.savedPipelines.filter((pipeline) => pipeline.name !== template.name),
      ...parkedPipeline(draft),
    ],
  };
}

function parkedPipeline(draft: PlaybookDraft): PlaybookPipelineEditorDraft[] {
  if (draft.milestones.length === 0 || draft.activePipelineName.trim() === "") return [];
  return [{ name: draft.activePipelineName, milestones: draft.milestones.map((milestone) => ({ ...milestone })) }];
}

/** Moves the station at `from` to insertion slot `to`; slots `from` and
    `from + 1` are the station's own edges, so both are no-ops. */
export function moveMilestoneToSlot(draft: PlaybookDraft, from: number, to: number): PlaybookDraft {
  if (from < 0 || from >= draft.milestones.length || to === from || to === from + 1) return draft;
  const milestones = [...draft.milestones];
  const [station] = milestones.splice(from, 1);
  if (!station) return draft;
  milestones.splice(Math.max(0, Math.min(to > from ? to - 1 : to, milestones.length)), 0, station);
  return { ...draft, milestones };
}

export function changeMilestoneRetryAt(
  draft: PlaybookDraft,
  index: number,
  retryDelaySeconds: number,
): PlaybookDraft {
  return {
    ...draft,
    milestones: draft.milestones.map((milestone, at) =>
      at === index ? { ...milestone, retryDelaySeconds } : milestone),
  };
}

/** The delivery path behind the one template a Project can start from. A
    Project with no saved Playbook is offered this rather than given it:
    adopting a template installs one completion Routine per stage and writes
    the document atomically. Merely seeing the offer writes nothing. */
function templateMilestone(
  id: string,
  title: string,
  completeWhen: string,
  retryDelaySeconds = PLAYBOOK_DEFAULT_RETRY_DELAY_SECONDS,
  approver: string | null = null,
  whileWaiting: PlaybookMilestoneDto["whileWaiting"] = { mode: "off", instructions: "" },
): PlaybookMilestoneDraft {
  return {
    id,
    title,
    gate: approver === null ? "automatic" : "human",
    routineId: null,
    retryDelaySeconds,
    completeWhen,
    whileWaiting,
    approver,
    deterministicCheck: null,
    agentReport: PLAYBOOK_DEFAULT_AGENT_REPORT,
  };
}

/** Every template begins here: the Task branch has commits of its own. It is
    a cheap local Git read that needs no agent Routine, so it is asked every
    minute. */
function committedMilestone(): PlaybookMilestoneDraft {
  return {
    ...templateMilestone("committed", "Committed", "The Task branch has at least one commit of its own.", 60),
    deterministicCheck: { kind: "branchCommitted", baseBranch: null },
  };
}

export const PLAYBOOK_STARTER: PlaybookDraft = {
  activePipelineName: "Ship to production",
  savedPipelines: [],
  milestones: [
    committedMilestone(),
    templateMilestone("pr-opened", "Pull request opened", "A pull request exists for the Task branch."),
    templateMilestone("ci-green", "Required CI checks passed", "Required checks pass on the Task branch head."),
    templateMilestone(
      "review-approved",
      "Review approved",
      "The pull request carries an approving review from the named person.",
      1800,
      "you",
    ),
    templateMilestone("deployed", "Deployed to production", "The deployed commit matches the Task branch head.", 3600),
  ],
};

export function playbookStarterDraft(): PlaybookDraft {
  return {
    activePipelineName: PLAYBOOK_STARTER.activePipelineName,
    milestones: PLAYBOOK_STARTER.milestones.map((milestone) => ({ ...milestone })),
    savedPipelines: [],
  };
}

/** A two-branch path: the work is reviewed and merged on dev, then goes out to
    master as its own reviewed pull request and is watched after it lands.
    `RELEASE-APPROVER` is a placeholder — a Project names its own release
    reviewer in that stage's configuration. */
export const PLAYBOOK_DEV_TO_PRODUCTION: PlaybookDraft = {
  activePipelineName: "Dev PR to production",
  savedPipelines: [],
  milestones: [
    committedMilestone(),
    templateMilestone("code-finished", "Code implementation completed", "The agent has stopped working and the Task branch carries its commits."),
    templateMilestone("dev-pr-opened", "Development pull request opened", "A pull request from the Task branch into dev exists."),
    templateMilestone(
      "dev-pr-approved",
      "Development pull request approved",
      "The dev pull request carries your own approving review.",
      1800,
      "you",
    ),
    templateMilestone(
      "review-requested",
      "Review requested",
      "A visible message asks REVIEWER to review this Task's development pull request.",
      1800,
      null,
      {
        mode: "ask",
        instructions: "When the development pull request exists and no request is visible, offer to have the existing Task Agent send one concise request to REVIEWER through an available Project communication tool. Do not choose a different recipient or destination silently.",
      },
    ),
    templateMilestone("dev-pr-merged", "Development pull request merged", "The dev pull request is merged, not just approved."),
    templateMilestone("master-pr-opened", "Master pull request opened", "A pull request from dev into master exists and contains this Task's commits."),
    templateMilestone("master-pr-sent", "Master review requested from RELEASE-APPROVER", "The master pull request requests a review from RELEASE-APPROVER.", 1800),
    templateMilestone("master-pr-merged", "Master pull request merged", "The master pull request is merged."),
    templateMilestone("master-deployed", "Deployed to production", "The commit running in production contains this Task's change.", 3600),
    // The last stage can become incomplete by finding an error, so it keeps
    // looking for a while rather than deciding early.
    templateMilestone("logs-clean", "Post-deployment logs remain clean", "No new error relating to this feature has appeared in the production logs since the deploy.", 3600),
  ],
};

export function playbookDevToProductionDraft(): PlaybookDraft {
  return {
    activePipelineName: PLAYBOOK_DEV_TO_PRODUCTION.activePipelineName,
    milestones: PLAYBOOK_DEV_TO_PRODUCTION.milestones.map((milestone) => ({ ...milestone })),
    savedPipelines: [],
  };
}

export type PlaybookTemplate = {
  id: string;
  /** Also the name of the Worker adopting it opens, so the sidebar says which
      pipeline the Worker runs. */
  name: string;
  summary: string;
  draft(): PlaybookDraft;
};

/** What a Project can start from. Each entry is one real delivery path; a
    further template is one entry here, not a new mechanism. */
export const PLAYBOOK_TEMPLATES: readonly PlaybookTemplate[] = [
  {
    id: "ship-to-production",
    name: "Ship to production",
    summary: "The Task branch gets its first commit, a PR opens, CI passes, someone signs it off, and it reaches production.",
    draft: playbookStarterDraft,
  },
  {
    id: "dev-pr-to-production",
    name: "Dev PR to production",
    summary:
      "A development PR you approve, a visible request to REVIEWER, then a master PR for RELEASE-APPROVER, followed by a production log check.",
    draft: playbookDevToProductionDraft,
  },
];

/** Adds the check policy a template owns to its local draft. No Worker or
    Routine is created here; Core materializes the whole Playbook atomically. */
export function playbookTemplateDraft(
  template: PlaybookTemplate,
): PlaybookDraft {
  const draft = template.draft();
  return {
    ...draft,
    milestones: draft.milestones.map((milestone) => ({
      ...milestone,
      workerId: null,
    })),
  };
}

export type PlaybookSaveDecision =
  | { kind: "conflict" }
  | { kind: "proceed"; params: PlaybookUpdateParams };

/** Internal Routine ids never cross the mutation boundary. The user edits
    check intent; Core owns identity reuse, replacement, and cleanup. */
export function playbookMilestonesForWire(
  milestones: readonly PlaybookMilestoneDraft[],
): PlaybookMilestoneDraftDto[] {
  return milestones.map(({ routineId: _routineId, ...milestone }) => milestone);
}

function playbookPipelinesForWire(
  pipelines: readonly PlaybookPipelineEditorDraft[],
): PlaybookPipelineDraftDto[] {
  return pipelines.map((pipeline) => ({
    name: pipeline.name,
    milestones: playbookMilestonesForWire(pipeline.milestones),
  }));
}

/** The document CAS comes from the revision the draft was edited against; the
    global store CAS is refreshed from the just-read snapshot so unrelated
    mutations elsewhere cannot invalidate an honest Playbook save. */
export function resolvePlaybookSave(
  projectId: string,
  draft: PlaybookDraft,
  basePlaybookRevision: number,
  latest: PlaybookGetResult,
): PlaybookSaveDecision {
  if ((latest.playbook?.revision ?? 0) !== basePlaybookRevision) return { kind: "conflict" };
  return {
    kind: "proceed",
    params: {
      projectId,
      activePipelineName: draft.activePipelineName,
      milestones: playbookMilestonesForWire(draft.milestones),
      savedPipelines: playbookPipelinesForWire(draft.savedPipelines),
      ...(draft.activeHours !== undefined ? { activeHours: draft.activeHours } : {}),
      expectedPlaybookRevision: basePlaybookRevision,
      expectedRevision: latest.stateRevision,
    },
  };
}

/** A refused document comes back named only by the field the daemon rejected —
    "playbook" on its own — which tells the user nothing they can act on. A bare
    token is turned into what it means; anything that already reads as a
    sentence is the daemon's own words and is passed through unchanged. */
export function playbookRefusalMessage(message: string): string {
  const said = message.trim();
  return /\s/.test(said) || said === ""
    ? said || "The daemon refused this playbook."
    : "The daemon refused this playbook. Each pipeline needs its own name, and every stage needs a completion Routine.";
}

export function truncatePlaybookLabel(value: string, maxCharacters = 24): string {
  const characters = [...value];
  return characters.length <= maxCharacters ? value : `${characters.slice(0, maxCharacters - 1).join("")}…`;
}

export function playbookStationApproverCaption(milestone: Pick<PlaybookMilestoneDraft, "gate" | "approver">): string | undefined {
  if (milestone.gate === "automatic") return undefined;
  return milestone.approver === null ? "needs an approver" : `waits on ${truncatePlaybookLabel(milestone.approver, 18)}`;
}

/* ---- Deterministic pull request checks. A step may be decided directly from
   the Task branch's pull request instead of by its agent Routine; the Routine
   stays as the fallback whenever the provider cannot answer. */

export const PLAYBOOK_CHECK_KINDS: readonly PlaybookDeterministicCheckKind[] = [
  "branchCommitted",
  "pullRequestOpen",
  "pullRequestChecksPassing",
  "pullRequestMerged",
];

export function playbookCheckKindLabel(kind: PlaybookDeterministicCheckKind): string {
  switch (kind) {
    case "pullRequestOpen": return "PR open";
    case "pullRequestChecksPassing": return "PR checks passing";
    case "pullRequestMerged": return "PR merged";
    case "branchCommitted": return "Committed";
    case "changeReachedBranch": return "Change reached";
  }
}

/** Only pull request checks name a target; commits are counted from the Task
    branch's own base. */
export function playbookCheckTakesBaseBranch(kind: PlaybookDeterministicCheckKind): boolean {
  return kind !== "branchCommitted";
}

/** The compact caption a step shows beside its cadence. */
export function playbookCheckCaption(check: PlaybookDeterministicCheckDto | null | undefined): string | undefined {
  if (!check) return undefined;
  const base = check.baseBranch ? ` → ${truncatePlaybookLabel(check.baseBranch, 16)}` : "";
  return `${playbookCheckKindLabel(check.kind)}${base}`;
}

export function playbookCheckDescription(check: PlaybookDeterministicCheckDto): string {
  const target = check.baseBranch ? ` into ${check.baseBranch}` : "";
  switch (check.kind) {
    case "pullRequestOpen": return `Passes when the Task branch has an open pull request${target}.`;
    case "pullRequestChecksPassing": return `Passes when the Task branch pull request${target} reports all build checks passing.`;
    case "pullRequestMerged": return `Passes when the Task branch pull request${target} is merged.`;
    case "branchCommitted": return "Passes when the Task branch has at least one commit of its own. Pushing is not required.";
    case "changeReachedBranch": return `Passes when the Task's change has reached${check.baseBranch ? ` ${check.baseBranch}` : " the branch"}.`;
  }
}

/** A human gate waits on a person, so switching to it drops any check; an
    automatic gate gives up its approver. */
export function playbookMilestoneWithGate<T extends PlaybookMilestoneDraft>(
  milestone: T,
  gate: PlaybookGateKind,
  approver: string | null = milestone.approver,
): T {
  return gate === "human"
    ? {
      ...milestone,
      gate,
      approver: approver ?? "",
      deterministicCheck: null,
      agentReport: milestone.agentReport === "trusted" ? PLAYBOOK_DEFAULT_AGENT_REPORT : milestone.agentReport,
      ...(milestone.restartOnNewPullRequest ? { restartOnNewPullRequest: false } : {}),
      ...(milestone.keepWatching ? { keepWatching: false } : {}),
    }
    : { ...milestone, gate, approver: null };
}

/** Sets the check of the stage whose completion Routine is `routineId`,
    wherever the Project keeps it. Undefined when there is no such stage or it
    is a human gate, which cannot take a check. */
export function changeMilestoneCheckForRoutine(
  draft: PlaybookDraft,
  routineId: string,
  check: PlaybookDeterministicCheckDto | null,
): PlaybookDraft | undefined {
  return changeMilestoneForRoutine(draft, routineId, (milestone) =>
    milestone.gate === "human" && check !== null ? undefined : { ...milestone, deterministicCheck: check });
}

/** Replaces the stage whose completion Routine is `routineId`, wherever the
    Project keeps it. Undefined when there is no such stage or `change`
    refuses it. */
function changeMilestoneForRoutine(
  draft: PlaybookDraft,
  routineId: string,
  change: (milestone: PlaybookMilestoneDraft) => PlaybookMilestoneDraft | undefined,
): PlaybookDraft | undefined {
  const apply = (milestones: PlaybookMilestoneDraft[]): PlaybookMilestoneDraft[] | undefined => {
    const index = milestones.findIndex((milestone) => milestone.routineId === routineId);
    const milestone = milestones[index];
    if (!milestone) return undefined;
    const changed = change(milestone);
    if (!changed) return undefined;
    return milestones.map((value, at) => at === index ? changed : value);
  };
  const active = apply(draft.milestones);
  if (active) return { ...draft, milestones: active };
  for (const [index, pipeline] of draft.savedPipelines.entries()) {
    const kept = apply(pipeline.milestones);
    if (kept) {
      return {
        ...draft,
        savedPipelines: draft.savedPipelines.map((value, at) => at === index ? { ...value, milestones: kept } : value),
      };
    }
  }
  return undefined;
}

export function playbookAgentReportLabel(policy: PlaybookAgentReportPolicy): string {
  switch (policy) {
    case "off": return "Ignore Task Agent reports";
    case "signal": return "Report triggers a check";
    case "trusted": return "Report passes the step";
  }
}

export function playbookAgentReportDescription(policy: PlaybookAgentReportPolicy): string {
  switch (policy) {
    case "off": return "The Task Agent cannot report this step; it is checked only on its own cadence.";
    case "signal": return "When the Task Agent reports this step reached, its check runs early. The report is context for the check, never proof.";
    case "trusted": return "When the Task Agent reports this step reached, the step passes without a separate check.";
  }
}

export const PLAYBOOK_STEWARD_DELIVERIES: readonly PlaybookStewardDelivery[] = ["onChange", "everyCheck"];

export function playbookStewardDeliveryLabel(delivery: PlaybookStewardDelivery): string {
  switch (delivery) {
    case "onChange": return "When the finding changes";
    case "everyCheck": return "On every check";
  }
}

export function playbookStewardDeliveryDescription(delivery: PlaybookStewardDelivery): string {
  switch (delivery) {
    case "onChange": return "The Steward is woken for a new or changed finding, or when an action the check declared due comes due. A repeated finding it already handled stays quiet.";
    case "everyCheck": return "Every check that does not pass wakes the Steward, even when its finding repeats one it already handled.";
  }
}

/** Sets when the stage whose completion Routine is `routineId` hands an
    unpassed check to the Steward. The default is left implicit so documents
    stay as they were written. */
export function changeMilestoneStewardDeliveryForRoutine(
  draft: PlaybookDraft,
  routineId: string,
  stewardDelivery: PlaybookStewardDelivery,
): PlaybookDraft | undefined {
  return changeMilestoneForRoutine(draft, routineId, ({ stewardDelivery: _previous, ...milestone }) =>
    stewardDelivery === "everyCheck" ? { ...milestone, stewardDelivery } : milestone);
}

/** Sets how the stage whose completion Routine is `routineId` treats its Task
    Agent's report. Undefined when there is no such stage, or when a human gate
    would trust one. */
export function changeMilestoneAgentReportForRoutine(
  draft: PlaybookDraft,
  routineId: string,
  agentReport: PlaybookAgentReportPolicy,
): PlaybookDraft | undefined {
  return changeMilestoneForRoutine(draft, routineId, (milestone) =>
    milestone.gate === "human" && agentReport === "trusted" ? undefined : { ...milestone, agentReport });
}

export const PLAYBOOK_EVALUATOR_MODEL_MAX_BYTES = 80;

/** A step's own evaluator model, trimmed; null when blank so the provider
    follows the Project setting. */
export function playbookStepModelChoice(value: string | null | undefined): string | null {
  const model = value?.trim() ?? "";
  return model ? model : null;
}

/** Why a typed step model cannot be saved, or undefined when it can. */
export function playbookStepModelIssue(value: string | null): string | undefined {
  if (value === null) return undefined;
  if (new TextEncoder().encode(value).length > PLAYBOOK_EVALUATOR_MODEL_MAX_BYTES) {
    return `A model name is at most ${PLAYBOOK_EVALUATOR_MODEL_MAX_BYTES} bytes.`;
  }
  // Control characters (code points below 0x20 and DEL..0x9F) are refused.
  if ([...value].some((character) => { const code = character.codePointAt(0)!; return code < 32 || (code >= 127 && code <= 159); })) {
    return "A model name cannot contain control characters.";
  }
  return undefined;
}

/** Sets the evaluator models of the stage whose completion Routine is
    `routineId`. A step that overrides no provider stores null, which follows
    the Project's Playbook evaluator settings. */
export function changeMilestoneEvaluatorModelsForRoutine(
  draft: PlaybookDraft,
  routineId: string,
  models: PlaybookStepEvaluatorModelsDto | null,
): PlaybookDraft | undefined {
  const codexModel = playbookStepModelChoice(models?.codexModel);
  const claudeModel = playbookStepModelChoice(models?.claudeModel);
  const evaluatorModels = codexModel === null && claudeModel === null ? null : { codexModel, claudeModel };
  return changeMilestoneForRoutine(draft, routineId, (milestone) => ({ ...milestone, evaluatorModels }));
}

/** "09:30" for 570 minutes past midnight. */
export function playbookMinuteLabel(minute: number): string {
  return `${String(Math.floor(minute / 60)).padStart(2, "0")}:${String(minute % 60).padStart(2, "0")}`;
}

/** Minutes past midnight for an "HH:MM" time input, or undefined. */
export function playbookMinuteFromLabel(value: string): number | undefined {
  const match = /^(\d{2}):(\d{2})$/.exec(value);
  if (!match) return undefined;
  const hours = Number(match[1]);
  const minutes = Number(match[2]);
  return hours < 24 && minutes < 60 ? hours * 60 + minutes : undefined;
}

export const PLAYBOOK_WEEKDAYS: readonly PlaybookWeekday[] = [
  "monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday",
];
const WEEKDAY_SHORT: Record<PlaybookWeekday, string> = {
  monday: "Mon", tuesday: "Tue", wednesday: "Wed", thursday: "Thu", friday: "Fri", saturday: "Sat", sunday: "Sun",
};

export function playbookWeekdayShortLabel(day: PlaybookWeekday): string {
  return WEEKDAY_SHORT[day];
}

/** Whether the window opens on `day`; a window without days opens daily. */
export function playbookActiveHoursOpensOn(hours: PlaybookActiveHoursDto, day: PlaybookWeekday): boolean {
  return !hours.weekdays || hours.weekdays.includes(day);
}

/** The window with `day` switched on or off, in week order. Every day on
    drops the list, so the window reads as daily. */
export function playbookToggleWeekday(hours: PlaybookActiveHoursDto, day: PlaybookWeekday): PlaybookActiveHoursDto {
  const open = !playbookActiveHoursOpensOn(hours, day);
  const days = PLAYBOOK_WEEKDAYS.filter((candidate) => candidate === day ? open : playbookActiveHoursOpensOn(hours, candidate));
  const { weekdays: _weekdays, ...daily } = hours;
  return days.length === PLAYBOOK_WEEKDAYS.length ? daily : { ...daily, weekdays: days };
}

export function playbookActiveHoursEqual(left: PlaybookActiveHoursDto | null, right: PlaybookActiveHoursDto | null): boolean {
  if (left === null || right === null) return left === right;
  return left.startMinute === right.startMinute && left.endMinute === right.endMinute
    && left.timeZone === right.timeZone && playbookWeekdaysLabel(left) === playbookWeekdaysLabel(right);
}

/** "Mon–Fri", "Mon, Wed", or "" for every day. */
export function playbookWeekdaysLabel(hours: PlaybookActiveHoursDto): string {
  const days = PLAYBOOK_WEEKDAYS.filter((day) => playbookActiveHoursOpensOn(hours, day));
  if (days.length === PLAYBOOK_WEEKDAYS.length) return "";
  const first = PLAYBOOK_WEEKDAYS.indexOf(days[0]!);
  const consecutive = days.length > 2 && days.every((day, index) => PLAYBOOK_WEEKDAYS.indexOf(day) === first + index);
  return consecutive
    ? `${WEEKDAY_SHORT[days[0]!]}–${WEEKDAY_SHORT[days[days.length - 1]!]}`
    : days.map((day) => WEEKDAY_SHORT[day]).join(", ");
}

/** Whether a window is open at `epochMs`, and if not when it next opens,
    read the way the daemon gates checks: on the window's own wall clock, with
    a window past midnight belonging to the day it opened. Undefined when
    this runtime does not know the zone. */
export type PlaybookActiveHoursState =
  | { open: true }
  | { open: false; opensInDays: number; opensOn: PlaybookWeekday; opensAtMinute: number };

export function playbookActiveHoursState(hours: PlaybookActiveHoursDto, epochMs: number): PlaybookActiveHoursState | undefined {
  let parts: Intl.DateTimeFormatPart[];
  try {
    parts = new Intl.DateTimeFormat("en-US", {
      timeZone: hours.timeZone, weekday: "long", hour: "2-digit", minute: "2-digit", hourCycle: "h23",
    }).formatToParts(new Date(epochMs));
  } catch {
    return undefined;
  }
  const part = (type: Intl.DateTimeFormatPartTypes) => parts.find((candidate) => candidate.type === type)?.value ?? "";
  const today = PLAYBOOK_WEEKDAYS.indexOf(part("weekday").toLowerCase() as PlaybookWeekday);
  const minute = Number(part("hour")) % 24 * 60 + Number(part("minute"));
  if (today < 0 || !Number.isFinite(minute)) return undefined;
  const dayAt = (offset: number) => PLAYBOOK_WEEKDAYS[(today + offset + 7) % 7]!;
  const opens = (offset: number) => playbookActiveHoursOpensOn(hours, dayAt(offset));
  const open = hours.startMinute < hours.endMinute
    ? opens(0) && minute >= hours.startMinute && minute < hours.endMinute
    : (minute >= hours.startMinute && opens(0)) || (minute < hours.endMinute && opens(-1));
  if (open) return { open: true };
  for (let days = 0; days <= 7; days += 1) {
    if ((days > 0 || hours.startMinute > minute) && opens(days)) {
      return { open: false, opensInDays: days, opensOn: dayAt(days), opensAtMinute: hours.startMinute };
    }
  }
  return undefined;
}

/** "Out of working hours · opens 09:00" (today), "opens tomorrow 09:00", or
    "opens Mon 09:00"; undefined while the window is open or unreadable. */
export function playbookOffHoursLabel(hours: PlaybookActiveHoursDto | null | undefined, epochMs: number): string | undefined {
  if (!hours) return undefined;
  const state = playbookActiveHoursState(hours, epochMs);
  if (!state || state.open) return undefined;
  const at = playbookMinuteLabel(state.opensAtMinute);
  const when = state.opensInDays === 0 ? at
    : state.opensInDays === 1 ? `tomorrow ${at}`
      : `${WEEKDAY_SHORT[state.opensOn]} ${at}`;
  return `Out of working hours · opens ${when}`;
}

/** "09:00–18:00 Mon–Fri Europe/Berlin", or "around the clock" without a window. */
export function playbookActiveHoursLabel(hours: PlaybookActiveHoursDto | null | undefined): string {
  if (!hours) return "around the clock";
  const days = playbookWeekdaysLabel(hours);
  return `${playbookMinuteLabel(hours.startMinute)}–${playbookMinuteLabel(hours.endMinute)}${days ? ` ${days}` : ""} ${hours.timeZone}`;
}

/** Why a window cannot be saved, or undefined when it can. The daemon still
    decides whether the zone exists. */
export function playbookActiveHoursIssue(hours: PlaybookActiveHoursDto | null): string | undefined {
  if (hours === null) return undefined;
  if (hours.startMinute === hours.endMinute) return "The window must open and close at different times.";
  if (hours.weekdays?.length === 0) return "Pick at least one day.";
  if (!/^[A-Za-z0-9/_+-]{1,64}$/.test(hours.timeZone)) return "Choose a time zone such as Europe/Berlin.";
  return undefined;
}

/** Sets the hours the stage whose completion Routine is `routineId` is
    checked in. Null follows the Playbook's hours. */
export function changeMilestoneActiveHoursForRoutine(
  draft: PlaybookDraft,
  routineId: string,
  activeHours: PlaybookActiveHoursDto | null,
): PlaybookDraft | undefined {
  return changeMilestoneForRoutine(draft, routineId, (milestone) => ({ ...milestone, activeHours }));
}

/** Why the last verdict came from the agent Routine although the step has a
    pull request check. `provider` names the Task's Git host when known. */
export function playbookFallbackReasonCopy(
  reason: PlaybookDeterministicFallbackReason,
  provider: GitHostProvider | null | undefined,
): string {
  const host = provider === "github" ? "GitHub" : provider === "azureDevOps" ? "Azure DevOps" : "The Git host";
  const cli = provider === "github" ? "GitHub CLI" : provider === "azureDevOps" ? "Azure DevOps CLI" : "Git host CLI";
  const detail = ((): string => {
    switch (reason) {
      case "noTaskBranch": return "the Task has no branch yet";
      case "unsupportedRepository": return "this repository is not on GitHub or Azure DevOps";
      case "providerUnavailable": return `${cli} is not available on this computer`;
      case "unauthorized": return `${host} not signed in`;
      case "offline": return `${host} unreachable`;
      case "rateLimited": return `${host} rate limit reached`;
      case "timeout": return `${host} did not answer in time`;
      case "providerFailure": return `${host} returned an error`;
      case "multipleMatches": return "several pull requests match the Task branch";
      case "checksUnsupported": return `${host} does not report build checks for this pull request`;
      case "commitsUnavailable": return "the Task branch's commits could not be counted";
      case "changeComparison": return "the code of the change's two pull requests differs";
    }
  })();
  return `Fell back to agent routine: ${detail}`;
}

/** Fallbacks the user fixes in Settings → Integrations. */
export function playbookFallbackNeedsIntegrations(reason: PlaybookDeterministicFallbackReason | null): boolean {
  return reason === "unauthorized" || reason === "providerUnavailable" || reason === "checksUnsupported";
}
