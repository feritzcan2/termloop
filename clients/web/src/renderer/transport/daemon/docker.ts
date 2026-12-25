import { TermLoopControlError, type AccessDeviceScope, type ContainerAssistantResult, type ContainerEngineResizeResult, type ParamsFor, type ResultFor } from "@termloop/contract/current";
import type { ControlConnection } from "../../access/access-connection.js";
import { cleanLine } from "../../model/untrusted.js";
import type { ConnectionIdentity } from "../../state/decision.js";
import { dockerRefusal, resizeRefusal, type DockerAnswer, type DockerPort, type DockerResult, type ResizeAnswer } from "../../state/docker.js";

/** Kept apart from the dashboard's other lists so none widens another. Only
    a full-scope connection sends them, and the daemon refuses any other. */
export const DOCKER_ADMIN_METHODS = [
  "containerEngine.capacity", "containerEngine.get", "containerEngine.resize", "containerEngine.resizeCancel", "containerEngine.setLimits",
  "containerAssistant.get", "containerAssistant.send", "containerAssistant.cancel", "containerAssistant.apply", "containerAssistant.discard", "containerAssistant.clear",
] as const;

export type DockerMethod = (typeof DOCKER_ADMIN_METHODS)[number];

type Live = Readonly<{ connection: ControlConnection; identity: ConnectionIdentity | null }>;

export function dockerAllowed(method: string, connectionScope: AccessDeviceScope, identity: ConnectionIdentity | null): method is DockerMethod {
  return (DOCKER_ADMIN_METHODS as readonly string[]).includes(method) && connectionScope === "full" && identity?.scope === "full";
}

function failure(error: unknown, what: string): string {
  if (!(error instanceof TermLoopControlError)) return `${what} failed: nothing could be sent.`;
  if (error.code === "capabilityDenied") return "The server does not allow this device to do that.";
  if (error.code === "methodNotFound") return "This server runs an older version that does not measure Docker.";
  if (error.code === undefined || error.code === "serviceBusy") return "The server did not answer.";
  const detail = cleanLine(error.message, 600);
  return detail ? `${what} failed: ${detail}` : `${what} failed.`;
}

/** The Docker port on one live connection. `onChanged` asks the dashboard to
    reload after something that may have changed a Project. */
export function daemonDocker(current: () => Live | null, onChanged: () => void): DockerPort {
  const call = async <M extends DockerMethod>(what: string, method: M, params: ParamsFor<M>): Promise<DockerResult<ResultFor<M>>> => {
    const live = current();
    if (!live) return { ok: false, message: "Not connected to the TermLoop server." };
    if (!dockerAllowed(method, live.connection.scope, live.identity)) return { ok: false, message: "Only an admin can see this." };
    try {
      return { ok: true, value: await live.connection.call(method, params) };
    } catch (error) {
      return { ok: false, message: failure(error, what) };
    }
  };
  const answered = (result: DockerResult<ContainerAssistantResult>): DockerAnswer => {
    if (!result.ok) return result;
    const { accepted, refusal, detail, assistant, setUpProjectId, otherContainers } = result.value;
    return accepted ? { ok: true, value: assistant, ...(setUpProjectId ? { setUpProjectId } : {}) } : { ok: false, message: dockerRefusal(refusal, cleanLine(detail, 600)), standing: assistant, ...(otherContainers ? { otherContainers } : {}) };
  };
  const resized = (result: DockerResult<ContainerEngineResizeResult>): ResizeAnswer => {
    if (!result.ok) return result;
    const { accepted, refusal, resize, otherContainers } = result.value;
    return accepted ? { ok: true, value: resize } : { ok: false, message: resizeRefusal(refusal) ?? "The server refused it.", ...(otherContainers ? { otherContainers } : {}) };
  };
  const confirming = (names: readonly string[] | undefined) => names ? { confirmedOtherContainers: [...names] } : {};
  return {
    capacity: async () => {
      const result = await call("Reading what Docker has", "containerEngine.capacity", {});
      return result.ok ? { ok: true, value: result.value.capacity } : result;
    },
    get: (span) => call("Reading what Docker has", "containerEngine.get", { span }),
    resize: async (memoryMb, confirmed) => resized(await call("Setting Docker's memory", "containerEngine.resize", { memoryMb, ...confirming(confirmed) })),
    resizeCancel: async (changeId) => resized(await call("Calling it off", "containerEngine.resizeCancel", { changeId })),
    setLimits: async (limits) => {
      const result = await call("Saving the limits", "containerEngine.setLimits", { limits });
      return result.ok ? { ok: true, value: result.value.limits } : result;
    },
    assistant: async () => {
      const result = await call("Reading the conversation", "containerAssistant.get", {});
      return result.ok ? { ok: true, value: result.value.assistant } : result;
    },
    send: async (text) => answered(await call("Sending", "containerAssistant.send", { text })),
    cancel: async (turnId) => answered(await call("Cancelling", "containerAssistant.cancel", { turnId })),
    apply: async (proposalId, confirmed) => {
      const result = answered(await call("Applying", "containerAssistant.apply", { proposalId, ...confirming(confirmed) }));
      onChanged();
      return result;
    },
    discard: async (proposalId) => answered(await call("Discarding", "containerAssistant.discard", { proposalId })),
    clear: async () => answered(await call("Clearing", "containerAssistant.clear", {})),
  };
}
