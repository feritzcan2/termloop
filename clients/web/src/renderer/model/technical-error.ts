import type { PlaybookDeterministicFallbackReason, PlaybookEvaluationDto, PlaybookStepProgressDto } from "@termloop/contract/current";
import { serviceName } from "./flow-tools.js";
import { toolParts } from "./outside-tools.js";
import { cleanLine, cleanText } from "./untrusted.js";
import type { WaitRemedy } from "./wait-remedy.js";

/** Why a step could not be answered: neither a yes nor a no. A person fixes
    the cause and has it tried again. Both read on after "Technical error:". */
export type TechnicalError = Readonly<{ message: string; /** The same for a card. */ cause: string; /** What ends it. */ remedy?: WaitRemedy }>;

export const FALLBACK_LABELS: Record<PlaybookDeterministicFallbackReason, string> = {
  noTaskBranch: "the Task has no branch",
  unsupportedRepository: "the repository host is not supported",
  providerUnavailable: "the Git host is unavailable",
  unauthorized: "the Git host refused the server's credentials",
  offline: "the server is offline",
  rateLimited: "the Git host rate-limited the server",
  timeout: "the Git host timed out",
  providerFailure: "the Git host returned an error",
  multipleMatches: "more than one pull request matches",
  checksUnsupported: "checks are not supported for this repository",
  commitsUnavailable: "commits could not be read",
  changeComparison: "the code of the change's two pull requests differs",
};

/** Fallbacks that will not clear without someone changing configuration. */
const STUCK_FALLBACKS: ReadonlySet<PlaybookDeterministicFallbackReason> = new Set([
  "unauthorized",
  "unsupportedRepository",
  "noTaskBranch",
  "multipleMatches",
]);

/** What keeps a step's agent from starting. */
const WAIT_REASONS: Partial<Record<NonNullable<PlaybookEvaluationDto["reason"]>, string>> = {
  outsideToolNotAllowed: "its agent uses an outside tool that is not allowed on this server",
  runEnvironmentMissing: "its agent runs commands, and this Project has no run environment turned on",
  containerRuntimeUnavailable: "the server cannot run containers now",
  runImageMissing: "the run environment's image is not on the server",
  runContainerFailed: "the container for its commands could not be started",
  runDiskLimit: "its run used more disk than the run environment allows and was stopped; an admin can raise the limit in the Project's settings",
  runCacheMissing: "the dependency cache is gone from the server's container engine; an admin must warm it again in the Project's settings",
  runNetworkUnavailable: "the server's container engine cannot limit its run to the allowed hosts; it needs Docker 28 or newer",
  runProxyImageMissing: "the proxy image its allowed hosts need is not on the server; an admin must pull it",
  runProxyFailed: "the proxy for its allowed hosts could not be started",
};

/** `reference` is a service, or the exact name of one of its tools. */
function noAccessTo(reference: string | null | undefined): string {
  return `no access to ${serviceName(toolParts(reference ?? "").service || reference)}`;
}

/** What the server reports, else what an older one lets see. */
export function technicalErrorOf(progress: PlaybookStepProgressDto | undefined, evaluation: PlaybookEvaluationDto | undefined): TechnicalError | null {
  const told = (message: string, cause = message): TechnicalError => ({ message, cause });
  const reported = progress?.verdict === "passed" ? undefined : progress?.technicalError;
  const missing = evaluation?.reason === "runEnvironmentMissing" ? { remedy: "runEnvironment" as const } : {};
  if (reported) return { ...missing, ...told(cleanText(reported.message, 600) || "no reason was given", reported.needs ? noAccessTo(reported.needs) : cleanLine(reported.message, 600) || "no reason was given") };
  const waits = evaluation?.reason ? WAIT_REASONS[evaluation.reason] : undefined;
  if (waits) return { ...missing, ...told(waits) };
  if (progress?.waitingOn?.kind === "connector") return told(noAccessTo(progress.waitingOn.reference));
  return progress?.deterministicFallback && STUCK_FALLBACKS.has(progress.deterministicFallback) ? told(FALLBACK_LABELS[progress.deterministicFallback]) : null;
}
