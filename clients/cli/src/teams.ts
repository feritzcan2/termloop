import type {
  AccessStatusDto,
  AgentAuthStatusDto,
  AgentCapabilityDto,
  GitHostProjectRepositoryResult,
  GitHubAppStatusResult,
  IntegrationStatusDto,
  Method,
  PlaybookGetResult,
  PlaybookMilestoneDto,
  PlaybookRunCommandsDto,
  PlaybookRuntimeResult,
  PlaybookTaskLineDto,
  ProjectDto,
  ProjectTaskAutomationConfigurationDto,
  StewardConfigurationGetResult,
  SystemVersionResult,
  TaskSourceImportPolicy,
  TaskSourceListResult,
  TaskSourcePullRequestDto,
  TermLoopControlClient,
} from "@termloop/contract/current";
import { CHANGE_PATHS, EXAMPLE_PLAYBOOK, playbookDocumentFrom, playbookProblems } from "./teams-playbook.js";
import { DEVELOPERS_METHOD, parseDevelopersArgs, runDevelopers, type DevelopersParams } from "./developers.js";
import { WORK_METHODS, isWorkCommand, isWorkParams, parseWorkArgs, runWork, type WorkCommand, type WorkParams } from "./work.js";

/// The commands an admin needs to set up a TermLoop Teams Project from a shell.
export type TeamsCommand =
  | "source-create" | "source-update" | "source-list" | "source-delete" | "source-refresh"
  | "playbook-apply" | "playbook-show" | "playbook-runtime"
  | "evaluator-show" | "evaluator-set" | "evaluator-clear"
  | "teams-status"
  | "developers"
  | WorkCommand;

export const TEAMS_COMMANDS: TeamsCommand[] = [
  "source-create", "source-update", "source-list", "source-delete", "source-refresh",
  "playbook-apply", "playbook-show", "playbook-runtime",
  "evaluator-show", "evaluator-set", "evaluator-clear",
  "teams-status",
  "developers",
  "work-start", "work-list", "work-cancel",
];

export function isTeamsCommand(value: string): value is TeamsCommand {
  return (TEAMS_COMMANDS as string[]).includes(value);
}

export const TEAMS_GROUPS = ["source", "playbook", "evaluator", "teams", "work"] as const;

type Permission = NonNullable<ProjectTaskAutomationConfigurationDto["permission"]>;
type Reasoning = NonNullable<ProjectTaskAutomationConfigurationDto["reasoning"]>;

export type SourceChanges = {
  name?: string;
  trackedBranches?: string[];
  enabled?: boolean;
  importPolicy?: TaskSourceImportPolicy;
  autoImportActiveTaskLimit?: number;
  refreshIntervalSeconds?: number;
  publishVerdicts?: boolean;
};

export type TeamsParams =
  | WorkParams
  | DevelopersParams
  | { command: "source-create"; projectId: string; name: string; trackedBranches: string[]; importPolicy: TaskSourceImportPolicy; autoImportActiveTaskLimit: number; refreshIntervalSeconds: number; publishVerdicts: boolean; onlyEnabledDevelopers: boolean }
  | { command: "source-update"; sourceId: string; changes: SourceChanges }
  | { command: "source-delete" | "source-refresh"; sourceId: string }
  | { command: "playbook-apply"; projectId: string; file: string }
  | { command: "playbook-apply"; printExample: true }
  | { command: "evaluator-set"; projectId: string; agentId: string; model: string; permission: Permission; reasoning: Reasoning; createWorktree: boolean; baseRef?: string }
  | { command: "source-list" | "playbook-show" | "playbook-runtime" | "evaluator-show" | "evaluator-clear" | "teams-status"; projectId: string };

const PERMISSIONS: Permission[] = ["default", "acceptEdits", "plan", "bypassPermissions"];
const REASONING: Reasoning[] = ["default", "low", "medium", "high", "xhigh", "max", "none", "thinking"];

/// The client surface the Teams commands use, so tests can record requests.
export type ControlCaller = Pick<TermLoopControlClient, "call">;

export function parseTeamsArgs(command: TeamsCommand, argv: string[]): TeamsParams {
  const option = (name: string) => {
    const index = argv.indexOf(name);
    return index >= 0 ? argv[index + 1] : undefined;
  };
  const required = (name: string) => option(name) ?? (() => { throw new Error(`missing ${name}`); })();
  const repeated = (name: string) => argv.flatMap<string>((value, index) => {
    const next = argv[index + 1];
    return value === name && next !== undefined ? [next] : [];
  });
  const integer = (name: string, min: number, max: number) => {
    const raw = option(name);
    if (raw === undefined) return undefined;
    const value = Number(raw);
    if (!Number.isSafeInteger(value) || value < min || value > max) throw new Error(`${name} must be a whole number from ${min} to ${max}`);
    return value;
  };
  const onOff = (name: string) => {
    const raw = option(name);
    if (raw === undefined) return undefined;
    if (raw !== "on" && raw !== "off") throw new Error(`${name} must be on or off`);
    return raw === "on";
  };
  const importPolicy = () => {
    const raw = option("--import-policy");
    if (raw === undefined) return undefined;
    if (raw !== "autoAdd" && raw !== "review") throw new Error("--import-policy must be autoAdd or review");
    return raw;
  };
  if (isWorkCommand(command)) return parseWorkArgs(command, required);
  switch (command) {
    case "source-create": {
      const trackedBranches = repeated("--branch");
      if (trackedBranches.length === 0) throw new Error("source create needs at least one --branch <name> (repeatable)");
      return {
        command,
        projectId: required("--project"),
        name: option("--name") ?? "Pull requests",
        trackedBranches,
        importPolicy: importPolicy() ?? "autoAdd",
        autoImportActiveTaskLimit: integer("--active-task-limit", 1, 50) ?? 5,
        refreshIntervalSeconds: integer("--refresh-interval", 60, 86_400) ?? 300,
        publishVerdicts: onOff("--publish-verdicts") ?? false,
        // An admin chooses whose changes to work on, see `developers`.
        onlyEnabledDevelopers: true,
      };
    }
    case "source-update": {
      if (argv.includes("--enable") && argv.includes("--disable")) throw new Error("use either --enable or --disable");
      const changes: SourceChanges = {};
      const name = option("--name");
      if (name !== undefined) changes.name = name;
      const branches = repeated("--branch");
      if (branches.length > 0) changes.trackedBranches = branches;
      if (argv.includes("--enable")) changes.enabled = true;
      if (argv.includes("--disable")) changes.enabled = false;
      const policy = importPolicy();
      if (policy !== undefined) changes.importPolicy = policy;
      const limit = integer("--active-task-limit", 1, 50);
      if (limit !== undefined) changes.autoImportActiveTaskLimit = limit;
      const interval = integer("--refresh-interval", 60, 86_400);
      if (interval !== undefined) changes.refreshIntervalSeconds = interval;
      const publish = onOff("--publish-verdicts");
      if (publish !== undefined) changes.publishVerdicts = publish;
      if (Object.keys(changes).length === 0) {
        throw new Error("source update needs at least one of --name, --branch (repeatable, replaces the list), --enable, --disable, --import-policy, --active-task-limit, --refresh-interval, --publish-verdicts on|off");
      }
      return { command, sourceId: required("--source"), changes };
    }
    case "source-delete":
    case "source-refresh":
      return { command, sourceId: required("--source") };
    case "developers":
      return parseDevelopersArgs(option, argv, required("--project"));
    case "playbook-apply":
      if (argv.includes("--print-example")) return { command, printExample: true };
      return { command, projectId: required("--project"), file: required("--file") };
    case "evaluator-set": {
      const agentId = required("--agent");
      const permission = option("--permission") ?? "plan";
      if (!PERMISSIONS.includes(permission as Permission)) throw new Error(`--permission must be one of ${PERMISSIONS.join(", ")}`);
      const reasoning = option("--reasoning") ?? "default";
      if (!REASONING.includes(reasoning as Reasoning)) throw new Error(`--reasoning must be one of ${REASONING.join(", ")}`);
      const baseRef = option("--base-ref");
      if (baseRef !== undefined && !/^refs\/remotes\/[^/]+\/.+/.test(baseRef)) throw new Error("--base-ref must be a remote branch ref such as refs/remotes/origin/development");
      return {
        command,
        projectId: required("--project"),
        agentId,
        model: required("--model"),
        permission: permission as Permission,
        reasoning: reasoning as Reasoning,
        createWorktree: argv.includes("--create-worktree"),
        ...(baseRef === undefined ? {} : { baseRef }),
      };
    }
    default:
      return { command, projectId: required("--project") };
  }
}

/// The primary control method each Teams command maps to. Composite commands
/// first read what the method needs (revisions, generations) or what the
/// output explains.
export const TEAMS_METHODS: Record<TeamsCommand, Method | undefined> = {
  "source-create": "taskSource.pullRequestCreate",
  "source-update": "taskSource.pullRequestUpdate",
  "source-list": "taskSource.list",
  "source-delete": "taskSource.delete",
  "source-refresh": "taskSource.refresh",
  "playbook-apply": "playbook.update",
  "playbook-show": "playbook.get",
  "playbook-runtime": "playbook.runtime",
  "evaluator-show": "project.taskAutomationGet",
  "evaluator-set": "project.taskAutomationSet",
  "evaluator-clear": "project.taskAutomationSet",
  "teams-status": undefined,
  developers: DEVELOPERS_METHOD,
  ...WORK_METHODS,
};

export type TeamsOutput = { json: unknown; human: string };
export type FileReader = (file: string) => Promise<string>;

export function examplePlaybookText(): string {
  return `${JSON.stringify(EXAMPLE_PLAYBOOK, null, 2)}\n`;
}

export async function runTeams(client: ControlCaller, params: TeamsParams, readFile: FileReader): Promise<TeamsOutput> {
  if (isWorkParams(params)) return runWork(client, params, readFile);
  switch (params.command) {
    case "developers":
      return runDevelopers(client, params);
    case "source-create": {
      const { stateRevision } = await client.call("taskSource.list", { projectId: params.projectId });
      const { command: _command, ...create } = params;
      const result = await client.call("taskSource.pullRequestCreate", { ...create, expectedRevision: stateRevision });
      return { json: result, human: [`Created pull-request source ${plain(result.source.id)}.`, ...sourceLines(result.source)].join("\n") };
    }
    case "source-update": {
      const { source, stateRevision } = await findPullRequestSource(client, params.sourceId);
      const changes = params.changes;
      const result = await client.call("taskSource.pullRequestUpdate", {
        sourceId: source.id,
        name: changes.name ?? source.name,
        enabled: changes.enabled ?? source.enabled,
        trackedBranches: changes.trackedBranches ?? source.trackedBranches,
        importPolicy: changes.importPolicy ?? source.importPolicy,
        autoImportActiveTaskLimit: changes.autoImportActiveTaskLimit ?? source.autoImportActiveTaskLimit,
        refreshIntervalSeconds: changes.refreshIntervalSeconds ?? source.refreshIntervalSeconds,
        publishVerdicts: changes.publishVerdicts ?? source.publishVerdicts ?? false,
        expectedGeneration: source.generation,
        expectedRevision: stateRevision,
      });
      return { json: result, human: [`Updated pull-request source ${plain(result.source.id)}.`, ...sourceLines(result.source)].join("\n") };
    }
    case "source-list": {
      const result = await client.call("taskSource.list", { projectId: params.projectId });
      const sources = result.pullRequestSources ?? [];
      const lines = sources.length === 0
        ? [`No pull-request source. Next: termloopctl source create --project ${params.projectId} --branch <branch> (repeatable)`]
        : sources.flatMap((source, index) => [...(index > 0 ? [""] : []), ...sourceLines(source)]);
      return { json: result, human: lines.join("\n") };
    }
    case "source-delete": {
      const { source, stateRevision } = await findPullRequestSource(client, params.sourceId);
      const result = await client.call("taskSource.delete", { sourceId: source.id, expectedGeneration: source.generation, expectedRevision: stateRevision });
      return { json: result, human: `Deleted pull-request source ${plain(result.sourceId)}. Tasks it imported stay.` };
    }
    case "source-refresh": {
      const { source } = await findPullRequestSource(client, params.sourceId);
      const result = await client.call("taskSource.refresh", { sourceId: source.id, expectedGeneration: source.generation });
      const human = result.failureReason
        ? `Refresh failed: ${failureText(result.failureReason)}.${nextForSourceFailure(result.failureReason, source.id)}`
        : `Refreshed: ${result.candidateCount} pull request${result.candidateCount === 1 ? "" : "s"} seen${result.truncated ? " (list truncated)" : ""}.`;
      return { json: result, human };
    }
    case "playbook-apply": {
      if ("printExample" in params) return { json: EXAMPLE_PLAYBOOK, human: examplePlaybookText().trimEnd() };
      const text = await readFile(params.file).catch((error: unknown) => {
        throw new Error(`cannot read the Playbook file ${params.file}: ${error instanceof Error ? error.message : String(error)}`);
      });
      const document = playbookDocumentFrom(text);
      const current = await client.call("playbook.get", { projectId: params.projectId });
      try {
        const result = await client.call("playbook.update", {
          projectId: params.projectId,
          ...document,
          expectedPlaybookRevision: current.playbook?.revision ?? 0,
          expectedRevision: current.stateRevision,
        });
        return { json: result, human: [`Applied Playbook revision ${result.playbook.revision}.`, ...playbookLines(result)].join("\n") };
      } catch (error) {
        throw refusalWithCauses(error, playbookProblems(document));
      }
    }
    case "playbook-show": {
      const result = await client.call("playbook.get", { projectId: params.projectId });
      return { json: result, human: playbookLines(result).join("\n") };
    }
    case "playbook-runtime": {
      const [playbook, runtime, tasks] = await Promise.all([
        client.call("playbook.get", { projectId: params.projectId }),
        client.call("playbook.runtime", { projectId: params.projectId }),
        client.call("task.list", { projectId: params.projectId, archiveScope: "active" }),
      ]);
      const titles = new Map(tasks.items.map((task) => [task.id, task.title]));
      return { json: runtime, human: runtimeLines(params.projectId, playbook, runtime, titles).join("\n") };
    }
    case "evaluator-show": {
      const facts = await evaluatorFacts(client, params.projectId);
      return { json: facts, human: evaluatorLines(params.projectId, facts).map(statusText).join("\n") };
    }
    case "evaluator-set": {
      const { configuration, stateRevision } = await client.call("project.taskAutomationGet", { projectId: params.projectId });
      if (configuration.workflowId) {
        throw new Error(`this Project's Task automation starts workflow ${plain(configuration.workflowId)}; an evaluator agent replaces it. Clear the workflow in the desktop app first.`);
      }
      if (!configuration.createWorktree && !params.createWorktree) {
        throw new Error([
          "the evaluator agent is stored as this Project's Task automation agent, which also gives every Task created by hand or from a Jira source a worktree and starts this agent in it (pull-request Tasks never get either).",
          "That needs worktree creation, which is off for this Project. Re-run with --create-worktree to accept it.",
        ].join(" "));
      }
      const baseRef = params.baseRef ?? configuration.baseRef;
      if (!baseRef) {
        throw new Error("this Project has no base branch for those worktrees yet; add --base-ref refs/remotes/origin/<branch> (pull-request Tasks never use it)");
      }
      const capabilities = await client.call("agent.capabilityList");
      const capability = capabilities.find((entry) => entry.agent_id === params.agentId);
      if (!capability) throw new Error(`no agent ${JSON.stringify(params.agentId)} on this daemon; known: ${capabilities.map((entry) => plain(entry.agent_id)).join(", ") || "none"}`);
      const result = await client.call("project.taskAutomationSet", {
        projectId: params.projectId,
        workflowId: null,
        createWorktree: true,
        worktreePrefix: configuration.worktreePrefix,
        baseRef,
        agentId: params.agentId,
        model: params.model,
        permission: params.permission,
        reasoning: params.reasoning,
        kickoffMessage: configuration.kickoffMessage,
        expectedRevision: stateRevision,
      });
      const warnings = capability.models.length > 0 && !capability.models.includes(params.model)
        ? [`Warning: ${plain(params.agentId)} does not list model ${JSON.stringify(plain(params.model))}; it lists ${capability.models.map(plain).join(", ")}.`]
        : [];
      const facts = await evaluatorFacts(client, params.projectId);
      return {
        json: result,
        human: [
          `Set the evaluator agent of Project ${plain(params.projectId)} (stored as its Task automation agent).`,
          ...warnings,
          ...evaluatorLines(params.projectId, facts).map(statusText),
        ].join("\n"),
      };
    }
    case "evaluator-clear": {
      const { configuration, stateRevision } = await client.call("project.taskAutomationGet", { projectId: params.projectId });
      const result = await client.call("project.taskAutomationSet", {
        projectId: params.projectId,
        workflowId: configuration.workflowId,
        createWorktree: configuration.createWorktree,
        worktreePrefix: configuration.worktreePrefix,
        baseRef: configuration.baseRef,
        agentId: null,
        model: null,
        permission: null,
        reasoning: null,
        kickoffMessage: null,
        expectedRevision: stateRevision,
      });
      return { json: result, human: `Cleared the Task automation agent of Project ${plain(params.projectId)}; the evaluator now falls back to its Steward agent, if one is configured.` };
    }
    case "teams-status": {
      const lines = await teamsStatus(client, params.projectId);
      return { json: { projectId: params.projectId, checks: lines }, human: lines.map(statusText).join("\n") };
    }
  }
}

async function findPullRequestSource(client: ControlCaller, sourceId: string): Promise<{ source: TaskSourcePullRequestDto; stateRevision: number }> {
  for (const project of await client.call("project.list")) {
    const listed = await client.call("taskSource.list", { projectId: project.id });
    const source = listed.pullRequestSources?.find((entry) => entry.id === sourceId);
    if (source) return { source, stateRevision: listed.stateRevision };
    if (listed.sources.some((entry) => entry.id === sourceId)) throw new Error(`source ${sourceId} is a Jira source; these commands manage pull-request sources only`);
  }
  throw new Error(`no pull-request source ${sourceId}; list them with termloopctl source list --project <id>`);
}

// ---------------------------------------------------------------------------
// Plain-text output

const UNSAFE_TEXT = /[\u0000-\u001f\u007f-\u009f\u200b-\u200f\u2028\u2029\u202a-\u202e\u2066-\u2069\ufeff]/g;

/// Daemon-supplied text as one inert line: control, line-break, and bidi
/// characters are dropped so a hostile name cannot move the cursor, recolor
/// the terminal, or reorder what the admin reads.
export function plain(value: unknown): string {
  return String(value ?? "").replace(/[\t\n\r]+/g, " ").replace(UNSAFE_TEXT, "");
}

/// JSON output with every C1 control, line separator, and bidi override
/// escaped (`JSON.stringify` already escapes C0). The value is unchanged.
export function safeJson(value: unknown, indent?: number): string {
  return JSON.stringify(value, null, indent).replace(/[\u007f-\u009f\u2028\u2029\u202a-\u202e\u2066-\u2069]/g, (character) => `\\u${character.charCodeAt(0).toString(16).padStart(4, "0")}`);
}

function when(epochMs: number | null | undefined): string {
  return typeof epochMs === "number" ? new Date(epochMs).toISOString() : "never";
}

/// How the daemon's `gh` finds its sign-in: it runs as the daemon's OS user
/// with an allowlisted environment that keeps HOME and XDG_CONFIG_HOME but
/// drops GH_TOKEN, GITHUB_TOKEN, and GH_CONFIG_DIR, so only that user's own
/// `gh auth login` counts.
const GH_SIGN_IN = "as the OS user the daemon runs as, run gh auth login (or gh auth login --with-token < token-file); the daemon's gh reads that user's ~/.config/gh (or $XDG_CONFIG_HOME/gh) and ignores GH_TOKEN, GITHUB_TOKEN and GH_CONFIG_DIR in the service environment. Check with gh auth status as that user";

const SOURCE_FAILURES: Record<string, string> = {
  credentialsMissing: "GitHub is not signed in for the daemon's user",
  credentialsInvalid: "GitHub refused the daemon's credentials",
  credentialsUnavailable: "the daemon could not read GitHub credentials",
  scopeInvalid: "the Project folder is not a Git checkout whose origin is a GitHub repository",
  rateLimited: "GitHub rate-limited the daemon",
  providerUnavailable: "GitHub could not be reached (gh missing, offline, or timed out)",
  responseTooLarge: "GitHub's answer was too large",
  malformedResponse: "GitHub's answer could not be read",
};

function failureText(reason: string): string {
  return `${SOURCE_FAILURES[reason] ?? "failed"} (${plain(reason)})`;
}

function nextForSourceFailure(reason: string, sourceId: string): string {
  const retry = `termloopctl source refresh --source ${sourceId}`;
  switch (reason) {
    case "credentialsMissing":
    case "credentialsInvalid":
    case "credentialsUnavailable":
      return ` Next: ${GH_SIGN_IN}, then ${retry}`;
    case "scopeInvalid":
      return ` Next: make the Project folder a clone whose origin is the GitHub repository (git remote -v), then ${retry}`;
    case "providerUnavailable":
      return ` Next: check that gh is installed on the daemon's PATH and GitHub is reachable (gh api rate_limit), then ${retry}`;
    case "rateLimited":
      return " Next: wait; the daemon retries on its own.";
    default:
      return ` Next: ${retry}`;
  }
}

const PUBLICATION_FAILURES: Record<string, string> = {
  permissionDenied: "GitHub refused the write; the daemon's GitHub account needs write access to commit statuses and pull request comments",
  credentialsInvalid: "GitHub refused the daemon's credentials",
  rateLimited: "GitHub rate-limited the writes",
  providerUnavailable: "GitHub could not be reached",
  notFound: "GitHub no longer finds the pull request or commit",
  rejected: "GitHub rejected the status or comment",
  malformedResponse: "GitHub's answer could not be read",
};

function sourceLines(source: TaskSourcePullRequestDto): string[] {
  const publication = source.verdictPublication;
  const lines = [
    `Pull-request source ${plain(source.name)} (${plain(source.id)}): ${source.enabled ? "enabled" : "disabled"}, ${plain(source.runtimeState)}`,
    `  Tracked branches: ${source.trackedBranches.map(plain).join(", ")}`,
    `  Import: ${source.importPolicy === "autoAdd" ? `automatic, up to ${source.autoImportActiveTaskLimit} active Tasks` : "review (candidates wait for someone to add them)"}; refresh every ${source.refreshIntervalSeconds}s`,
    `  Last successful refresh: ${when(source.lastSuccessfulAtEpochMs)}; last attempt: ${when(source.lastAttemptAtEpochMs)}; pull requests seen: ${source.candidateCount}${source.truncated ? " (truncated)" : ""}`,
    `  Failure: ${source.failureReason ? failureText(source.failureReason) : "none"}${source.retryAfterEpochMs ? `; retry after ${when(source.retryAfterEpochMs)}` : ""}`,
    `  Verdict publication: ${source.publishVerdicts ? "on" : "off"}`,
    ...(source.onlyEnabledDevelopers ? [`  Developers: only those turned on (termloopctl developers --project ${plain(source.projectId)})`] : []),
  ];
  if (source.publishVerdicts && publication) {
    lines.push(`  Last published: ${when(publication.lastPublishedAtEpochMs)}; last failure: ${publication.failureReason ? `${PUBLICATION_FAILURES[publication.failureReason] ?? "failed"} (${plain(publication.failureReason)}), ${publication.failedTaskCount} Task${publication.failedTaskCount === 1 ? "" : "s"} affected` : "none"}`);
  }
  return lines;
}

/// The exits of a step that differ from "yes: next, no: stay".
function exitsText(milestone: PlaybookMilestoneDto): string {
  const { onYes, onNo } = milestone;
  const step = (id: string | undefined) => `go to ${plain(id ?? "")}`;
  const yes = !onYes || onYes.kind === "next" ? "" : `, on yes: ${onYes.kind === "done" ? "done" : step(onYes.milestoneId)}`;
  const no = !onNo || onNo.kind === "stay" ? "" : `, on no: ${onNo.kind === "stop" ? "stop, needs a person" : step(onNo.milestoneId)}`;
  return `${yes}${no}`;
}

/// What a step does once answered, beside its fixer.
function actionsText({ onYesActions, onNoActions }: PlaybookMilestoneDto): string {
  const told = (actions: PlaybookMilestoneDto["onYesActions"], answer: string) => (actions ?? []).map((action) => action.kind === "agent"
    ? `, on ${answer} an agent does ${JSON.stringify(plain(action.name ?? ""))} outside TermLoop with ${(action.tools ?? []).map(plain).join(", ")}`
    : action.kind === "pullRequest"
    ? `, on ${answer} Team agent ${plain(action.teamAgentId ?? "")} does ${JSON.stringify(plain(action.name ?? ""))} and TermLoop opens a pull request with it, ${action.waits ? "which the change waits for" : "and the change goes on"}`
    : `, comments on ${answer}`).join("");
  return `${told(onYesActions, "yes")}${told(onNoActions, "no")}`;
}

function playbookLines(result: PlaybookGetResult): string[] {
  const playbook = result.playbook;
  if (!playbook || playbook.milestones.length === 0) return ["No Playbook applied. Next: termloopctl playbook apply --project <id> --file <playbook.json> (start from: termloopctl playbook apply --print-example)"];
  return [
    `Playbook revision ${playbook.revision}, pipeline ${JSON.stringify(plain(playbook.activePipelineName))}, ${playbook.milestones.length} step${playbook.milestones.length === 1 ? "" : "s"}:`,
    ...playbook.milestones.map((milestone, index) => {
      const check = milestone.deterministicCheck;
      const decidedBy = milestone.gate === "human"
        ? `person (${plain(milestone.approver)})`
        : check ? `check ${check.kind}${check.baseBranch ? ` ${plain(check.baseBranch)}` : ""}` : milestone.teamAgentId ? `Team agent ${plain(milestone.teamAgentId)}` : "evaluator agent";
      return `  ${index + 1}. ${plain(milestone.title)} [${plain(milestone.id)}], decided by ${decidedBy}${milestone.fixerTeamAgentId ? `, fixed by Team agent ${plain(milestone.fixerTeamAgentId)}` : ""}, rechecked every ${milestone.retryDelaySeconds}s${exitsText(milestone)}${actionsText(milestone)}`;
    }),
    "  Then: done.",
    ...(playbook.maxStepEntries === undefined ? [] : [`  Exits bring a Task into the same step at most ${playbook.maxStepEntries} time${playbook.maxStepEntries === 1 ? "" : "s"}.`]),
    ...(playbook.changePath === undefined ? [] : [`  Between branches: ${CHANGE_PATHS[playbook.changePath] ?? plain(playbook.changePath)}.`]),
    ...(playbook.independentLines ? ["  Lines: independent. Each step that waits for a branch starts its own line, and no line waits for another."] : []),
    ...(playbook.savedPipelines.length > 0 ? [`Saved pipelines: ${playbook.savedPipelines.map((pipeline) => JSON.stringify(plain(pipeline.name))).join(", ")}`] : []),
  ];
}

const EVALUATION_REASONS: Record<string, string> = {
  noEvaluatorAgent: "no evaluator agent is configured, or the configured one cannot run here",
  evaluatorUnavailable: "the evaluator could not start for this Task; the daemon log has the reason (Task Playbook evaluator unavailable)",
  teamAgentMissing: "the step names a Team agent this server does not have; choose another in the Playbook",
  teamAgentUnavailable: "the Team agent the step names uses a provider that cannot run here",
  outsideToolNotAllowed: "the Team agent the step names uses an outside tool that is not allowed on this server; an admin allows it on the dashboard under Agents, Outside tools",
  runEnvironmentMissing: "the Team agent the step names runs commands, and the Project has no enabled run environment; set one up in its dashboard settings",
  containerRuntimeUnavailable: "the server's container engine is missing or does not answer; start it or check that the daemon's account may use it",
  runImageMissing: "the image of the Project's run environment is not on the server; pull it there",
  runContainerFailed: "the container for the step's commands could not be started; the daemon log has the reason",
  runDiskLimit: "the run used more disk than the Project's run environment allows and was stopped; raise its limit in the dashboard settings",
  runCacheMissing: "the Project's dependency cache is gone from the server's container engine; warm it again in the dashboard settings",
  runNetworkUnavailable: "the server's container engine cannot limit a run to the allowed hosts; it needs Docker 28 or newer",
  runProxyImageMissing: "the proxy image the allowed hosts need is not on the server; pull it there, the dashboard settings name it",
  runProxyFailed: "the proxy for the run's allowed hosts could not be started; the container engine on the server refused or timed out",
  evaluationCapacity: "all evaluator slots are busy; it starts when one finishes",
  noUnambiguousTaskAgent: "the Task has no single Task Agent to fork",
  forkUnsupported: "the Task Agent cannot be forked",
  forkUnavailable: "the Task Agent fork is unavailable",
};

/// The step's agent may run commands, but this Project gives it nothing to run
/// them in. A fact, not a problem to solve.
const READS_ONLY = "the Project has no run environment turned on, so the agent only reads and runs no tests or other commands";

function commandsLine(commands: PlaybookRunCommandsDto): string {
  if (commands.ran === 0) return "none ran";
  return `${commands.ran} ran, ${commands.failed} did not exit with 0, ${commands.lastExitCode === undefined ? "the last timed out" : `last exit ${commands.lastExitCode}`}`;
}

const FIXER_REASONS: Record<string, string> = {
  fixerCannotWrite: "the Team agent the step names as its fixer has no permission to write code",
  workspaceFailed: "the code of the commit could not be prepared; the daemon log has the reason",
  githubAppMissing: "the server has no GitHub App and no access token for the repository, and a fix is never pushed with its own login; add one on the dashboard's GitHub page",
  githubAppNotInstalled: "the server's GitHub App is not installed on the repository",
  githubAppSuspended: "the server's GitHub App is suspended on the repository",
  githubAppContentsRead: "the server's GitHub App may only read the repository; raise Contents to read and write on GitHub and accept it on the installation",
  githubTokenRejected: "GitHub does not accept the access token stored for the repository's owner; replace it on the dashboard's GitHub page",
  githubTokenContentsRead: "the stored access token may not push to the repository; set Contents to read and write on GitHub, then check the token again on the dashboard's GitHub page",
  githubUnavailable: "GitHub did not answer; the daemon tries again",
  pullRequestRefused: "the pull request is closed or moved on, or its branch is a tracked, default or protected one",
};

function runtimeLines(projectId: string, playbook: PlaybookGetResult, runtime: PlaybookRuntimeResult, titles: Map<string, string>): string[] {
  const task = (id: string) => `${plain(titles.get(id) ?? "Task")} (${plain(id)})`;
  const milestones = playbook.playbook?.milestones ?? [];
  if (milestones.length === 0) return playbookLines(playbook);
  const walking = runtime.steps.reduce((count, step) => count + step.waitingTaskIds.length, 0);
  const lines = [`Pipeline ${JSON.stringify(plain(runtime.activePipelineName))}: ${walking} Task${walking === 1 ? "" : "s"} walking, ${runtime.doneTaskIds.length} done${runtime.stoppedTasks?.length ? `, ${runtime.stoppedTasks.length} stopped` : ""}.`];
  milestones.forEach((milestone, index) => {
    const step = runtime.steps.find((entry) => entry.milestoneId === milestone.id);
    const waiting = step?.waitingTaskIds ?? [];
    lines.push(`Step ${index + 1} ${plain(milestone.title)}: ${waiting.length === 0 ? "no Tasks" : `${waiting.length} Task${waiting.length === 1 ? "" : "s"}`}`);
    if (step?.readingOnly && !milestone.deterministicCheck) lines.push(`  Reading only: ${READS_ONLY}.`);
    for (const taskId of waiting) {
      const progress = step?.progress.find((entry) => entry.taskId === taskId);
      const evaluation = runtime.evaluations.find((entry) => entry.taskId === taskId);
      if (evaluation?.reason) {
        lines.push(`  - ${task(taskId)}: cannot be evaluated: ${EVALUATION_REASONS[evaluation.reason] ?? plain(evaluation.reason)} (${plain(evaluation.reason)})${evaluation.reason === "noEvaluatorAgent" ? `. Next: termloopctl evaluator set --project ${projectId} --agent <claude|codex> --model <model>` : ""}`);
      } else if (evaluation) {
        lines.push(`  - ${task(taskId)}: being evaluated now (${plain(evaluation.mode)}${evaluation.sessionId ? `, session ${plain(evaluation.sessionId)}` : ""})`);
      } else if (!progress) {
        lines.push(`  - ${task(taskId)}: not checked yet`);
      }
      // A recorded answer stays visible until a newer one replaces it, also
      // while a later attempt is running or could not run.
      if (progress) {
        const on = progress.waitingOn ? `, waiting on ${plain(progress.waitingOn.kind)}${progress.waitingOn.reference ? ` ${plain(progress.waitingOn.reference)}` : ""}` : "";
        const fallback = progress.deterministicFallback ? `, check fell back: ${plain(progress.deterministicFallback)}` : "";
        const answer = `${plain(progress.verdict)} by ${plain(progress.evaluator)}${on}${fallback}; next check ${when(progress.nextAttemptAtEpochMs)}`;
        lines.push(evaluation ? `    Last result: ${answer}` : `  - ${task(taskId)}: ${answer}`);
        if (progress.readingOnly) lines.push("    Answered by reading only: the Project had no run environment turned on, so no tests or other commands ran.");
        if (progress.evidence) lines.push(`    Evidence: ${plain(progress.evidence)}`);
      }
      const here = (entry: { taskId: string; milestoneId: string }) => entry.taskId === taskId && entry.milestoneId === milestone.id;
      const run = runtime.fixerRuns?.find(here);
      if (run) {
        const result = run.outcome === "pushed" ? `pushed ${plain(run.pushedCommit ?? "")}${run.summary ? `: ${plain(run.summary)}` : ""}` : run.outcome === "inProgress" ? "working on a fix now" : `pushed nothing: ${plain(run.reason ?? "")}`;
        lines.push(`    Fixer ${plain(run.teamAgentName)}, attempt ${run.attempt}: ${result}`);
        if (run.commands) lines.push(`    Its commands: ${commandsLine(run.commands)}`);
      }
      const wait = runtime.fixerWaits?.find(here);
      for (const opened of runtime.actionRuns?.filter((entry) => here(entry) && entry.kind === "pullRequest") ?? []) {
        const pull = opened.pullRequest;
        const result = pull ? `#${pull.number} to ${plain(pull.baseBranch)}, ${plain(pull.state)}${pull.shared ? ", opened for another change" : ""}` : plain(opened.state);
        const reason = opened.reason ?? opened.waitReason;
        lines.push(`    ${plain(opened.name ?? "Pull request")}: ${result}${reason ? ` (${plain(reason)})` : ""}${opened.holds ? "; the change waits for it" : ""}`);
        if (opened.message) lines.push(`      Its agent: ${plain(opened.message)}`);
      }
      if (wait) lines.push(`    Fixer has not started: ${wait.reason ? `${FIXER_REASONS[wait.reason] ?? EVALUATION_REASONS[wait.reason] ?? "waiting"} (${plain(wait.reason)})` : "it starts soon"}`);
    }
  });
  if (runtime.pullRequestNeeds?.length) lines.push(`A step opens pull requests, and this Project lacks: ${runtime.pullRequestNeeds.map((need) => need === "runEnvironment" ? "a run environment that is turned on" : "a GitHub App or access token that may write").join(", ")}.`);
  for (const stopped of runtime.stoppedTasks ?? []) {
    const why = stopped.reason === "stepEntryLimitReached"
      ? `exits led to ${plain(stopped.limitedMilestoneTitle ?? "a step")} too often`
      : "the step was answered no";
    lines.push(`Stopped, needs a person: ${task(stopped.taskId)} at ${plain(stopped.milestoneTitle)}: ${why} (${plain(stopped.reason)}), ${when(stopped.stoppedAtEpochMs)}`);
    if (stopped.evidence) lines.push(`    Evidence: ${plain(stopped.evidence)}`);
  }
  if (runtime.taskLines?.length) lines.push("Lines: independent.");
  for (const { taskId, lines: states } of runtime.taskLines ?? []) {
    lines.push(`  ${task(taskId)}`);
    for (const line of states) {
      const start = milestones.find((milestone) => milestone.id === line.startMilestoneId)?.title ?? line.startMilestoneId;
      const at = milestones.find((milestone) => milestone.id === line.milestoneId)?.title ?? line.milestoneId ?? "a step";
      lines.push(`    ${start === null ? "Pull request" : plain(start)}: ${lineState(line, plain(at))}${line.startedAtEpochMs === undefined ? "" : `, started ${when(line.startedAtEpochMs)}`}`);
    }
  }
  if (runtime.doneTaskIds.length > 0) lines.push(`Done: ${runtime.doneTaskIds.map(task).join(", ")}`);
  return lines;
}

function lineState(line: PlaybookTaskLineDto, step: string): string {
  switch (line.state) {
    case "notStarted": return "not started";
    case "at": return `at ${step}`;
    case "done": return "done";
    case "stopped": return `stopped at ${step}, needs a person`;
    case "notFollowed": return "not followed, the change was there before its steps were";
    default: return plain(line.state);
  }
}

function refusalWithCauses(error: unknown, problems: string[]): Error {
  const code = typeof error === "object" && error && "code" in error ? String(error.code) : undefined;
  if (code !== "invalidParams" && code !== "invalidMessage") return error instanceof Error ? error : new Error(String(error));
  const message = error instanceof Error ? error.message : String(error);
  const causes = problems.length > 0
    ? ["Problems found in the file:", ...problems.map((problem) => `  - ${problem}`)]
    : ["No cause found in the file itself; the daemon also refuses an unknown activeHours time zone and watches it does not admit."];
  const refusal = new Error([`the daemon refused the Playbook: ${plain(message)}`, ...causes].join("\n"));
  (refusal as Error & { code?: string }).code = code;
  return refusal;
}

// ---------------------------------------------------------------------------
// Evaluator agent and status

export type StatusLine = { check: string; ok: boolean | null; detail: string; next?: string };

function statusText(line: StatusLine): string {
  const mark = line.ok === true ? "[ok]" : line.ok === false ? "[no]" : "[??]";
  return `${mark} ${line.check}: ${line.detail}${line.next ? ` Next: ${line.next}` : ""}`;
}

type Settled<T> = { value: T } | { error: string };

async function settle<T>(promise: Promise<T>): Promise<Settled<T>> {
  try {
    return { value: await promise };
  } catch (error) {
    const code = typeof error === "object" && error && "code" in error ? `${String(error.code)}: ` : "";
    return { error: `${code}${error instanceof Error ? error.message : String(error)}` };
  }
}

type EvaluatorFacts = {
  automation: Settled<{ configuration: ProjectTaskAutomationConfigurationDto }>;
  steward: Settled<StewardConfigurationGetResult>;
  capabilities: Settled<AgentCapabilityDto[]>;
  auth: Settled<AgentAuthStatusDto[]>;
};

async function evaluatorFacts(client: ControlCaller, projectId: string): Promise<EvaluatorFacts> {
  const [automation, steward, capabilities, auth] = await Promise.all([
    settle(client.call("project.taskAutomationGet", { projectId })),
    settle(client.call("steward.configurationGet", { projectId })),
    settle(client.call("agent.capabilityList")),
    settle(client.call("agent.authStatusList", {})),
  ]);
  return { automation, steward, capabilities, auth };
}

/// The evaluator the daemon would choose, in its own order: the Project's
/// Task automation agent when agent, model, permission and reasoning are all
/// set, else the Steward configuration's agent. Its permission and any model
/// override come from the Steward's Playbook evaluator settings, else `plan`.
type ChosenEvaluator = { agentId: string; model: string; reasoning: string; origin: string };

function evaluatorCandidates(facts: EvaluatorFacts): { fromAutomation: ChosenEvaluator | null; fromSteward: ChosenEvaluator | null } | null {
  if ("error" in facts.automation) return null;
  const automation = facts.automation.value.configuration;
  const steward = "value" in facts.steward ? facts.steward.value.configuration : null;
  const fromAutomation = automation.agentId && automation.model && automation.permission && automation.reasoning
    ? { agentId: automation.agentId, model: automation.model, reasoning: automation.reasoning, origin: "Project Task automation" }
    : null;
  const fromSteward = steward ? { agentId: steward.agentId, model: steward.model, reasoning: steward.reasoning, origin: `Steward configuration (${steward.enabled ? "enabled" : "disabled"})` } : null;
  return { fromAutomation, fromSteward };
}

function evaluatorLines(projectId: string, facts: EvaluatorFacts): StatusLine[] {
  const check = "Evaluator agent";
  if ("error" in facts.automation) return [{ check, ok: null, detail: `could not read Task automation: ${plain(facts.automation.error)}` }];
  const { fromAutomation, fromSteward } = evaluatorCandidates(facts)!;
  const steward = "value" in facts.steward ? facts.steward.value.configuration : null;
  const chosen = fromAutomation ?? fromSteward;
  if (!chosen) {
    return [{
      check,
      ok: false,
      detail: "none: pull-request Tasks wait with noEvaluatorAgent at every step that names no Team agent.",
      next: `termloopctl evaluator set --project ${projectId} --agent <claude|codex> --model <model> [--reasoning <level>] [--create-worktree --base-ref refs/remotes/origin/<branch>]`,
    }];
  }
  const settings = steward?.playbookEvaluator;
  const modelOverride = settings ? (chosen.agentId === "claude" ? settings.claudeModel : chosen.agentId === "codex" ? settings.codexModel : null) : null;
  const lines: StatusLine[] = [{
    check,
    ok: true,
    detail: `${plain(chosen.agentId)}, model ${plain(modelOverride ?? chosen.model)}${modelOverride ? " (Steward evaluator setting)" : ""}, reasoning ${plain(chosen.reasoning)}, from ${chosen.origin}; runs with permission ${plain(settings?.permission ?? "plan")}${settings ? " (Steward evaluator setting)" : " (evaluator default)"}; a step's evaluatorModels override the model.`,
  }];
  if (fromAutomation && fromSteward) lines[0]!.detail += ` A Steward agent (${plain(fromSteward.agentId)}) is the fallback.`;
  const capability = "value" in facts.capabilities ? facts.capabilities.value.find((entry) => entry.agent_id === chosen.agentId) : undefined;
  const auth = "value" in facts.auth ? facts.auth.value.find((entry) => entry.agentId === chosen.agentId) : undefined;
  const signIn = chosen.agentId === "claude" || chosen.agentId === "codex"
    ? `termloopctl agent login --agent ${chosen.agentId}`
    : `sign in ${plain(chosen.agentId)} as the user the daemon runs as on this server`;
  if (!capability) {
    lines.push({ check: "Evaluator agent availability", ok: "error" in facts.capabilities ? null : false, detail: "error" in facts.capabilities ? `could not read agents: ${plain(facts.capabilities.error)}` : `this daemon does not offer ${plain(chosen.agentId)}.`, next: `termloopctl evaluator set --project ${projectId} --agent <claude|codex> --model <model>` });
  } else if (!capability.available) {
    lines.push({ check: "Evaluator agent availability", ok: false, detail: `${plain(capability.label)} is not available here${capability.degraded_reason ? ` (${plain(capability.degraded_reason)})` : ""}.`, next: chosen.agentId === "claude" || chosen.agentId === "codex" ? `termloopctl agent install --agent ${chosen.agentId} (or install its CLI on the daemon's PATH by hand), then termloopctl agent status` : `install the ${plain(chosen.agentId)} CLI on the daemon's PATH and restart the daemon` });
  } else {
    const version = capability.version ? ` ${plain(capability.version)}` : "";
    const degraded = capability.degraded_reason ? `, degraded: ${plain(capability.degraded_reason)}` : "";
    lines.push({ check: "Evaluator agent availability", ok: true, detail: `${plain(capability.label)}${version} installed${degraded}` });
  }
  if (auth) {
    const ok = auth.authState === "signedIn" ? true : auth.authState === "signedOut" ? false : null;
    lines.push({
      check: "Evaluator agent sign-in",
      ok,
      detail: auth.authState === "signedIn" ? "signed in. Plan or subscription: not checked; signed in does not mean the account can run the agent." : auth.authState === "signedOut" ? "signed out." : "unknown (the daemon could not tell).",
      ...(ok === true ? {} : { next: signIn }),
    });
  } else if ("error" in facts.auth) {
    lines.push({ check: "Evaluator agent sign-in", ok: null, detail: `could not read sign-in state: ${plain(facts.auth.error)}` });
  }
  return lines;
}

export async function teamsStatus(client: ControlCaller, projectId: string): Promise<StatusLine[]> {
  const projects = await client.call("project.list");
  const project = projects.find((entry: ProjectDto) => entry.id === projectId);
  if (!project) throw new Error(`no Project ${projectId}; list them with termloopctl project-list`);
  const [version, repository, integrations, github, sources, playbook, runtime, access, evaluator] = await Promise.all([
    settle(client.call("system.version")),
    settle(client.call("gitHost.projectRepository", { projectId })),
    settle(client.call("integration.statusList", { refresh: true })),
    settle(client.call("githubApp.status")),
    settle(client.call("taskSource.list", { projectId })),
    settle(client.call("playbook.get", { projectId })),
    settle(client.call("playbook.runtime", { projectId })),
    settle(client.call("access.status")),
    evaluatorFacts(client, projectId),
  ]);
  return [
    { check: "Project", ok: true, detail: `${plain(project.name)} at ${plain(project.folder_path)}` },
    ...teamsModeLines(version),
    repositoryLine(repository),
    githubLine(integrations, repository, github),
    ...sourceStatusLines(projectId, sources),
    ...evaluatorLines(projectId, evaluator),
    ...evaluatorTrustLines(project.folder_path, evaluator),
    ...playbookStatusLines(projectId, playbook, runtime),
    ...accessLines(access),
  ];
}

/// Nothing for a daemon too old to say what it is.
function teamsModeLines(version: Settled<SystemVersionResult>): StatusLine[] {
  const check = "Teams mode";
  switch ("value" in version ? version.value.serverMode : undefined) {
    case "teams": return [{ check, ok: true, detail: "on" }];
    case "desktop": return [{
      check,
      ok: false,
      detail: "this is a Desktop daemon: it follows no pull requests and serves no dashboard.",
      next: "set TERMLOOP_PRODUCT=teams in the environment the daemon starts with, and start it again",
    }];
    default: return [];
  }
}

const TRUST_CHOICES: Record<string, string> = {
  claude: "Yes, I trust this folder",
  codex: "Trust and continue",
};

/// Under the read-only `plan` permission, the default, Claude and Codex
/// evaluators of pull-request Tasks run once, non-interactively (`claude -p`,
/// `codex exec`), which never asks about folder trust. Only a wider evaluator
/// permission keeps the provider's terminal interface, where a first-run
/// prompt with nobody at the terminal stops it. The daemon cannot see an
/// agent's trust list, so that reminder is never [ok].
function evaluatorTrustLines(folder: string, facts: EvaluatorFacts): StatusLine[] {
  const candidates = evaluatorCandidates(facts);
  const chosen = candidates ? candidates.fromAutomation ?? candidates.fromSteward : null;
  if (!chosen) return [];
  const steward = "value" in facts.steward ? facts.steward.value.configuration : null;
  const permission = steward?.playbookEvaluator?.permission ?? "plan";
  if (permission === "plan" && (chosen.agentId === "claude" || chosen.agentId === "codex")) return [];
  const agent = plain(chosen.agentId);
  const choice = TRUST_CHOICES[chosen.agentId];
  return [{
    check: "Evaluator folder trust",
    ok: null,
    detail: `unknown: the evaluator runs with permission ${plain(permission)}, so ${agent} starts in its terminal interface, and the daemon cannot tell whether it already trusts ${plain(folder)} for the OS user the daemon runs as. Pull-request evaluators start there with nobody at the terminal; one stopped at a trust, sign-in, subscription or approval prompt is stopped after 2 minutes and its step is blocked.`,
    next: `as the OS user the daemon runs as, run ${agent} once in ${plain(folder)}${choice ? `, choose "${choice}"` : " and accept its trust prompt"}, check that it answers a prompt, then quit it (a named agent account keeps its own trust list: do it signed in to that account); or let the evaluator run with permission plan, which needs no trust`,
  }];
}

function repositoryLine(repository: Settled<GitHostProjectRepositoryResult>): StatusLine {
  const check = "GitHub repository";
  if ("error" in repository) return { check, ok: null, detail: `could not read: ${plain(repository.error)}` };
  const value = repository.value;
  if (value.repository_provider === "github" && value.repository_owner && value.repository_name) {
    return { check, ok: true, detail: `github.com/${plain(value.repository_owner)}/${plain(value.repository_name)}` };
  }
  return {
    check,
    ok: false,
    detail: `the Project folder's origin is not a GitHub repository${value.reason ? ` (${plain(value.reason)})` : value.repository_provider ? ` (${plain(value.repository_provider)})` : ""}.`,
    next: "point origin at the GitHub repository: git -C <project folder> remote set-url origin https://github.com/<owner>/<repo>.git",
  };
}

function githubLine(integrations: Settled<{ integrations: IntegrationStatusDto[] }>, repository: Settled<GitHostProjectRepositoryResult>, status: Settled<GitHubAppStatusResult>): StatusLine {
  // An access token an admin stored for the repository's owner stands in for
  // the login; a daemon without them does not know the method.
  const owner = "value" in repository ? repository.value.repository_owner?.toLowerCase() : undefined;
  const token = "value" in status && owner ? status.value.tokens?.find((entry) => entry.owner.toLowerCase() === owner) : undefined;
  if (token) {
    const stored = `stored for ${plain(token.owner)}, acts as ${plain(token.accountLogin)}`;
    return token.state === "accepted"
      ? { check: "GitHub access token", ok: true, detail: stored }
      : { check: "GitHub access token", ok: false, detail: `${stored}; ${token.state === "expired" ? "it has expired" : "GitHub does not accept it"}.`, next: "replace it on the dashboard's GitHub page" };
  }
  const check = "GitHub sign-in (gh)";
  if ("error" in integrations) return { check, ok: null, detail: `could not read: ${plain(integrations.error)}` };
  const github = integrations.value.integrations.filter((entry) => entry.provider === "github");
  const connected = github.find((entry) => entry.state === "connected");
  if (connected) return { check, ok: true, detail: `connected${connected.account ? ` as ${plain(connected.account)}` : ""}${connected.credentialSource ? ` via ${plain(connected.credentialSource)}` : ""}` };
  const state = github[0]?.state ?? "notConfigured";
  const next = state === "notInstalled"
    ? `install the GitHub CLI (gh) on the daemon's PATH, then ${GH_SIGN_IN}`
    : GH_SIGN_IN;
  return { check, ok: false, detail: `${plain(state)}.`, next };
}

function sourceStatusLines(projectId: string, sources: Settled<TaskSourceListResult>): StatusLine[] {
  const check = "Pull-request source";
  if ("error" in sources) return [{ check, ok: null, detail: `could not read: ${plain(sources.error)}` }];
  const list = sources.value.pullRequestSources ?? [];
  if (list.length === 0) {
    return [{ check, ok: false, detail: "none: no pull request becomes a Task.", next: `termloopctl source create --project ${projectId} --branch <branch> (repeatable) [--publish-verdicts on]` }];
  }
  return list.flatMap((source): StatusLine[] => {
    const name = `${check} ${plain(source.name)} (${plain(source.id)})`;
    const summary = `tracks ${source.trackedBranches.map(plain).join(", ")}; last successful refresh ${when(source.lastSuccessfulAtEpochMs)}`;
    const sourceLine: StatusLine = !source.enabled
      ? { check: name, ok: false, detail: `disabled; ${summary}.`, next: `termloopctl source update --source ${source.id} --enable` }
      : source.failureReason
        ? { check: name, ok: false, detail: `enabled; ${summary}; failing: ${failureText(source.failureReason)}.`, next: nextForSourceFailure(source.failureReason, source.id).replace(/^ Next: /, "") }
        : source.lastSuccessfulAtEpochMs === null
          ? { check: name, ok: false, detail: `enabled; ${summary}; not refreshed yet.`, next: `termloopctl source refresh --source ${source.id}` }
          : { check: name, ok: true, detail: `enabled; ${summary}; ${source.candidateCount} pull request${source.candidateCount === 1 ? "" : "s"} seen.` };
    const publication = source.verdictPublication;
    const publicationLine: StatusLine = !source.publishVerdicts
      ? { check: "Verdict publication", ok: false, detail: "off: verdicts stay in TermLoop.", next: `termloopctl source update --source ${source.id} --publish-verdicts on` }
      : publication?.failureReason
        ? { check: "Verdict publication", ok: false, detail: `on; last failure: ${PUBLICATION_FAILURES[publication.failureReason] ?? "failed"} (${plain(publication.failureReason)}), ${publication.failedTaskCount} Task${publication.failedTaskCount === 1 ? "" : "s"} affected${publication.retryAfterEpochMs ? `, retry after ${when(publication.retryAfterEpochMs)}` : ""}.`, next: "fix the daemon's GitHub access (gh auth status); publication retries on its own" }
        : { check: "Verdict publication", ok: true, detail: `on; last published ${when(publication?.lastPublishedAtEpochMs)}; no failure.` };
    return [sourceLine, publicationLine];
  });
}

function playbookStatusLines(projectId: string, playbook: Settled<PlaybookGetResult>, runtime: Settled<PlaybookRuntimeResult>): StatusLine[] {
  const check = "Playbook";
  if ("error" in playbook) return [{ check, ok: null, detail: `could not read: ${plain(playbook.error)}` }];
  const document = playbook.value.playbook;
  if (!document || document.milestones.length === 0) {
    return [{ check, ok: false, detail: "none applied: Tasks are not walked.", next: `termloopctl playbook apply --project ${projectId} --file <playbook.json> (example: termloopctl playbook apply --print-example)` }];
  }
  const lines: StatusLine[] = [{ check, ok: true, detail: `revision ${document.revision}, ${JSON.stringify(plain(document.activePipelineName))}: ${document.milestones.map((milestone) => plain(milestone.title)).join(" -> ")} -> done` }];
  if ("error" in runtime) {
    lines.push({ check: "Playbook runtime", ok: null, detail: `could not read: ${plain(runtime.error)}` });
    return lines;
  }
  const value = runtime.value;
  const readingOnly = document.milestones.filter((milestone) => !milestone.deterministicCheck && value.steps.some((step) => step.milestoneId === milestone.id && step.readingOnly));
  if (readingOnly.length > 0) lines.push({ check: "Reading only", ok: true, detail: `${readingOnly.map((milestone) => plain(milestone.title)).join(", ")}: ${READS_ONLY}.` });
  const walking = value.steps.reduce((count, step) => count + step.waitingTaskIds.length, 0);
  const blocked = value.evaluations.filter((evaluation) => evaluation.reason);
  if (blocked.length > 0) {
    const reasons = [...new Set(blocked.map((evaluation) => evaluation.reason!))];
    lines.push({
      check: "Playbook runtime",
      ok: false,
      detail: `${walking} Task${walking === 1 ? "" : "s"} walking; ${blocked.length} cannot be evaluated: ${reasons.map((reason) => `${EVALUATION_REASONS[reason] ?? reason} (${reason})`).join("; ")}.`,
      next: reasons.includes("noEvaluatorAgent") ? `termloopctl evaluator set --project ${projectId} --agent <claude|codex> --model <model>` : `termloopctl playbook runtime --project ${projectId}`,
    });
  } else {
    lines.push({ check: "Playbook runtime", ok: true, detail: `${walking} Task${walking === 1 ? "" : "s"} walking, ${value.doneTaskIds.length} done, ${value.evaluations.length} being evaluated. Details: termloopctl playbook runtime --project ${projectId}` });
  }
  return lines;
}

function accessLines(access: Settled<AccessStatusDto>): StatusLine[] {
  if ("error" in access) return [{ check: "Access plane", ok: null, detail: `could not read: ${plain(access.error)}` }];
  const value = access.value;
  const plane: StatusLine = !value.enabled
    ? { check: "Access plane", ok: false, detail: "disabled: no dashboard or remote client can connect.", next: "termloopctl access enable --port <port>" }
    : !value.listening
      ? { check: "Access plane", ok: false, detail: `enabled but not listening${value.error ? `: ${plain(value.error)}` : ""}.`, next: "termloopctl access enable --port <free port>" }
      : { check: "Access plane", ok: true, detail: `enabled, listening on 127.0.0.1:${value.port}; fingerprint ${plain(value.server_fingerprint)}` };
  const webRoot = value.browser_access?.web_root ?? null;
  const origins = value.browser_access?.allowed_origins ?? [];
  return [
    plane,
    webRoot
      ? { check: "Dashboard web root", ok: true, detail: plain(webRoot) }
      : { check: "Dashboard web root", ok: false, detail: "not set: the dashboard is not served.", next: "termloopctl access browser --web-root <built dashboard dir>" },
    origins.length > 0
      ? { check: "Allowed browser origins", ok: true, detail: origins.map(plain).join(", ") }
      : { check: "Allowed browser origins", ok: false, detail: "none: browsers are refused.", next: "termloopctl access browser --allow-origin https://<dashboard host> (repeatable)" },
  ];
}
