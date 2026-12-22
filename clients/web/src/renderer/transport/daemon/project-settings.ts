import { TermLoopControlError, type AccessDeviceScope, type ParamsFor, type PlaybookDto, type ResultFor, type TaskSourcePullRequestDto } from "@termloop/contract/current";
import type { ControlConnection } from "../../access/access-connection.js";
import { cleanLine } from "../../model/untrusted.js";
import type { ConnectionIdentity } from "../../state/decision.js";
import type { SetupResult } from "../../state/project-setup.js";
import type { ProjectSettingsPort } from "../../state/project-settings.js";
import { PLAYBOOK_CHANGED, playbookUpdateParams, withStepAgents, type StepAgentsResult } from "../../state/step-agents.js";

/** Every control method a Project's settings page sends, kept apart from
    the dashboard's other lists so none widens another. */
export const PROJECT_SETTINGS_METHODS = ["taskSource.list", "taskSource.pullRequestUpdate", "playbook.get", "playbook.update"] as const;

export type ProjectSettingsMethod = (typeof PROJECT_SETTINGS_METHODS)[number];

/** Only a connection the daemon reported as full scope sends any of them. */
export function settingsAllowed(method: string, connectionScope: AccessDeviceScope, identity: ConnectionIdentity | null): method is ProjectSettingsMethod {
  return (PROJECT_SETTINGS_METHODS as readonly string[]).includes(method) && connectionScope === "full" && identity?.scope === "full";
}

type UpdateCall = (method: "taskSource.pullRequestUpdate", params: ParamsFor<"taskSource.pullRequestUpdate">) => Promise<ResultFor<"taskSource.pullRequestUpdate">>;

/** Changes only whether `source` publishes its results. The operation takes
    the whole source, so `source` must be the server's current one; its
    generation makes the server refuse an outdated copy. */
export async function updatePublishResults(call: UpdateCall, source: TaskSourcePullRequestDto, publish: boolean, stateRevision: number): Promise<void> {
  if ((source.publishVerdicts ?? false) === publish) return;
  await call("taskSource.pullRequestUpdate", {
    sourceId: source.id,
    name: source.name,
    enabled: source.enabled,
    trackedBranches: source.trackedBranches,
    importPolicy: source.importPolicy,
    autoImportActiveTaskLimit: source.autoImportActiveTaskLimit,
    refreshIntervalSeconds: source.refreshIntervalSeconds,
    publishVerdicts: publish,
    expectedGeneration: source.generation,
    expectedRevision: stateRevision,
  });
}

function settingsFailure(error: unknown): string {
  if (!(error instanceof TermLoopControlError)) return "The change could not be sent.";
  if (error.code === "capabilityDenied") return "The server does not allow this device to change settings.";
  if (error.code === "conflict") return "The settings changed on the server meanwhile. Nothing was saved; try again.";
  if (error.code === undefined || error.code === "serviceBusy") return "The server did not answer. Check the setting before trying again.";
  const detail = cleanLine(error.message, 600);
  return detail ? `Saving failed: ${detail}` : "Saving failed.";
}

const UPDATE_ATTEMPTS = 3;

/** Saves the Playbook as `edited` makes it from the one the server has now,
    if that is still the revision the edit was made on. The server's own
    revision also moves with unrelated work, so losing to that alone is tried
    again. */
export async function updatePlaybook(connection: ControlConnection, projectId: string, playbookRevision: number, edited: (playbook: PlaybookDto) => PlaybookDto): Promise<StepAgentsResult> {
  for (let attempt = 1; ; attempt += 1) {
    const { playbook, stateRevision } = await connection.call("playbook.get", { projectId });
    if (playbook?.revision !== playbookRevision) return PLAYBOOK_CHANGED;
    try {
      const saved = await connection.call("playbook.update", playbookUpdateParams(edited(playbook), stateRevision));
      return { ok: true, playbook: saved.playbook };
    } catch (error) {
      if (attempt >= UPDATE_ATTEMPTS || !(error instanceof TermLoopControlError) || error.code !== "conflict") throw error;
    }
  }
}

/** The settings port on one live connection. `onChanged` asks the dashboard
    to reload after an attempt. */
export function daemonProjectSettings(
  current: () => Readonly<{ connection: ControlConnection; identity: ConnectionIdentity | null }> | null,
  onChanged: () => void,
): ProjectSettingsPort {
  /** One change on the live connection, sent only for an admin. */
  const change = async <T>(run: (connection: ControlConnection) => Promise<T>): Promise<T | Readonly<{ ok: false; message: string }>> => {
    const live = current();
    if (!live) return { ok: false, message: "Not connected to the TermLoop server." };
    const { connection, identity } = live;
    if (!PROJECT_SETTINGS_METHODS.every((method) => settingsAllowed(method, connection.scope, identity))) {
      return { ok: false, message: "This device can only view, so it cannot change settings." };
    }
    try {
      return await run(connection);
    } catch (error) {
      return { ok: false, message: settingsFailure(error) };
    } finally {
      onChanged();
    }
  };
  return {
    setPublishResults: (projectId, sourceId, publish) => change<SetupResult<null>>(async (connection) => {
      const listed = await connection.call("taskSource.list", { projectId });
      const source = listed.pullRequestSources?.find((value) => value.id === sourceId);
      if (!source) return { ok: false, message: "The server no longer has this pull-request source." };
      await updatePublishResults((method, params) => connection.call(method, params), source, publish, listed.stateRevision);
      return { ok: true, value: null };
    }),
    setStepAgents: (projectId, playbookRevision, choices) => change((connection) => updatePlaybook(connection, projectId, playbookRevision, (playbook) => withStepAgents(playbook, choices))),
  };
}
