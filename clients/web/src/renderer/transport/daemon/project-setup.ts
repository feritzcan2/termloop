import { TermLoopControlError, type AccessDeviceScope, type ParamsFor, type ResultFor } from "@termloop/contract/current";
import type { ControlConnection } from "../../access/access-connection.js";
import { cleanLine } from "../../model/untrusted.js";
import type { ConnectionIdentity } from "../../state/decision.js";
import {
  originBranches,
  type ProjectSetupPort,
  type SetupFinished,
  type SetupPlan,
  type SetupResult,
} from "../../state/project-setup.js";
import { agentChoices, githubCheck } from "../../state/server-readiness.js";
import { updatePublishResults } from "./project-settings.js";

/** Every control method "Add project" sends, kept apart from the
    dashboard's reads and its one decision write so neither list widens
    the other. Only a connection the daemon reported as full scope sends
    any of them, and the daemon refuses every one for a read-only device. */
export const PROJECT_SETUP_METHODS = [
  "integration.statusList",
  "githubApp.status",
  "agent.capabilityList",
  "agent.authStatusList",
  "project.cloneGitHubRepository",
  "project.listLocalBranches",
  "taskSource.list",
  "taskSource.pullRequestCreate",
  "taskSource.pullRequestUpdate",
  "playbook.template",
  "playbook.get",
  "playbook.update",
  "project.taskAutomationGet",
  "project.taskAutomationSet",
] as const;

export type ProjectSetupMethod = (typeof PROJECT_SETUP_METHODS)[number];

export function setupAllowed(method: string, connectionScope: AccessDeviceScope, identity: ConnectionIdentity | null): method is ProjectSetupMethod {
  return (PROJECT_SETUP_METHODS as readonly string[]).includes(method) && connectionScope === "full" && identity?.scope === "full";
}

export class SetupRefused extends Error {
  constructor(method: string) {
    super(`the dashboard does not send ${method} on this connection`);
    this.name = "SetupRefused";
  }
}

type SetupCalls = Readonly<{
  call: <M extends ProjectSetupMethod>(method: M, params: ParamsFor<M>) => Promise<ResultFor<M>>;
}>;

function setupCalls(connection: ControlConnection, identity: ConnectionIdentity | null): SetupCalls {
  return {
    call: (method, params) => setupAllowed(method, connection.scope, identity)
      ? connection.call(method, params)
      : Promise.reject(new SetupRefused(String(method))),
  };
}

/** The pull-request source "Add project" creates, with the CLI's defaults. */
const SOURCE_DEFAULTS = {
  name: "Pull requests",
  importPolicy: "autoAdd",
  autoImportActiveTaskLimit: 5,
  refreshIntervalSeconds: 300,
} as const;

/** What a refused call means for the admin. The daemon's own message for
    an add-project refusal is fixed copy written for them. */
export function setupFailure(error: unknown, what: string): string {
  if (error instanceof SetupRefused) return "This device can only view, so it cannot add Projects.";
  if (error instanceof TermLoopControlError) {
    if (error.code === "capabilityDenied") return "The server does not allow this device to add Projects.";
    if (error.code === "conflict") return `${what} changed on the server meanwhile. Try again.`;
    if (error.code === undefined || error.code === "serviceBusy") return `The server did not answer while ${what.toLowerCase()} ran. Check the overview before trying again.`;
    const detail = cleanLine(error.message, 600);
    return detail ? `${what} failed: ${detail}` : `${what} failed.`;
  }
  return `${what} could not be sent.`;
}

async function attempt<T>(what: string, run: () => Promise<T>): Promise<SetupResult<T>> {
  try {
    return { ok: true, value: await run() };
  } catch (error) {
    return { ok: false, message: setupFailure(error, what) };
  }
}

async function settled<T>(run: () => Promise<T>): Promise<T | null> {
  try { return await run(); } catch { return null; }
}

/** The setup port on one live connection. `onChanged` asks the dashboard
    to reload once something was written. */
export function daemonProjectSetup(
  current: () => Readonly<{ connection: ControlConnection; identity: ConnectionIdentity | null }> | null,
  onChanged: () => void,
): ProjectSetupPort {
  const calls = (): SetupCalls => {
    const live = current();
    if (!live) throw new TermLoopControlError("Not connected to the TermLoop server", undefined, undefined);
    return setupCalls(live.connection, live.identity);
  };
  return {
    readiness: () => attempt("Reading the server's setup", async () => {
      const client = calls();
      const [integrations, github, capabilities, auth] = await Promise.all([
        settled(() => client.call("integration.statusList", { refresh: true })),
        settled(() => client.call("githubApp.status", {})),
        client.call("agent.capabilityList", {}),
        settled(() => client.call("agent.authStatusList", {})),
      ]);
      return { github: githubCheck(integrations?.integrations ?? null, github), agents: agentChoices(capabilities, auth) };
    }),
    cloneRepository: (repository) => attempt("Adding the repository", async () => {
      const project = await calls().call("project.cloneGitHubRepository", { repository });
      onChanged();
      return project;
    }),
    remoteBranches: (projectId) => attempt("Reading the branches", async () => originBranches(await calls().call("project.listLocalBranches", { projectId }))),
    finish: (plan) => attempt("Applying the setup", async () => {
      try {
        return await finishSetup(calls(), plan);
      } finally {
        onChanged();
      }
    }),
  };
}

/** Creates the pull-request source (one the Project already has only takes
    the choice whether to publish results),
    applies the template as the Project's Playbook and sets the default agent,
    each through the same operations the CLI uses. Safe to run again after
    a partial failure. */
async function finishSetup(client: SetupCalls, plan: SetupPlan): Promise<SetupFinished> {
  const { projectId } = plan;
  const trackedBranches = [...plan.trackedBranches];
  const sources = await client.call("taskSource.list", { projectId });
  let sourceCreated = false;
  const existing = sources.pullRequestSources?.find((source) => source.projectId === projectId);
  if (existing) {
    await updatePublishResults((method, params) => client.call(method, params), existing, plan.publishResults, sources.stateRevision);
  } else {
    await client.call("taskSource.pullRequestCreate", { projectId, trackedBranches, ...SOURCE_DEFAULTS, publishVerdicts: plan.publishResults, onlyEnabledDevelopers: true, expectedRevision: sources.stateRevision });
    sourceCreated = true;
  }
  const template = await client.call("playbook.template", { template: plan.template, trackedBranches });
  const current = await client.call("playbook.get", { projectId });
  await client.call("playbook.update", {
    projectId,
    activePipelineName: template.activePipelineName,
    milestones: template.milestones,
    savedPipelines: template.savedPipelines,
    ...(template.maxStepEntries === undefined ? {} : { maxStepEntries: template.maxStepEntries }),
    expectedPlaybookRevision: current.playbook?.revision ?? 0,
    expectedRevision: current.stateRevision,
  });
  const capabilities = await client.call("agent.capabilityList", {});
  const agent = capabilities.find((entry) => entry.agent_id === plan.agentId);
  const model = plan.model && agent?.models.includes(plan.model) ? plan.model : agent?.models[0];
  if (!agent || !model) throw new TermLoopControlError(`the server no longer offers ${plan.agentId}`, "notFound", undefined);
  const automation = await client.call("project.taskAutomationGet", { projectId });
  await client.call("project.taskAutomationSet", {
    workflowId: null,
    projectId,
    createWorktree: true,
    worktreePrefix: automation.configuration.worktreePrefix,
    baseRef: `refs/remotes/origin/${trackedBranches[0]}`,
    agentId: agent.agent_id,
    model,
    permission: "plan",
    reasoning: "default",
    kickoffMessage: automation.configuration.kickoffMessage,
    expectedRevision: automation.stateRevision,
  });
  return { sourceCreated, developersStartOff: existing ? existing.onlyEnabledDevelopers ?? false : true, pipelineName: template.activePipelineName, branches: existing?.trackedBranches ?? trackedBranches };
}

