/// An uncaught renderer error, sent to the main process so it can reach the
/// same error reporting as main-process errors.
export type RendererErrorReport = {
  kind: "error" | "unhandledRejection";
  name: string;
  message: string;
  stack?: string;
};

const NAME_LIMIT = 200;
const MESSAGE_LIMIT = 2_000;
const STACK_LIMIT = 16_000;

function bounded(value: string, limit: number): string {
  return value.length > limit ? value.slice(0, limit) : value;
}

/** Describes a thrown value, which may be any JavaScript value. */
export function rendererErrorReport(kind: RendererErrorReport["kind"], thrown: unknown, fallbackMessage = ""): RendererErrorReport {
  if (thrown instanceof Error) {
    return {
      kind,
      name: bounded(thrown.name || "Error", NAME_LIMIT),
      message: bounded(thrown.message, MESSAGE_LIMIT),
      ...(typeof thrown.stack === "string" ? { stack: bounded(thrown.stack, STACK_LIMIT) } : {}),
    };
  }
  const message = thrown === undefined ? fallbackMessage : typeof thrown === "string" ? thrown : stringifyThrown(thrown);
  return { kind, name: "NonError", message: bounded(message, MESSAGE_LIMIT) };
}

function stringifyThrown(value: unknown): string {
  try {
    return JSON.stringify(value) ?? String(value);
  } catch {
    return String(value);
  }
}

/** Accepts only a well-formed, size-bounded report from the renderer. */
export function parseRendererErrorReport(value: unknown): RendererErrorReport | undefined {
  if (typeof value !== "object" || value === null) return undefined;
  const candidate = value as Record<string, unknown>;
  if (candidate.kind !== "error" && candidate.kind !== "unhandledRejection") return undefined;
  if (typeof candidate.name !== "string" || typeof candidate.message !== "string") return undefined;
  if (candidate.stack !== undefined && typeof candidate.stack !== "string") return undefined;
  return {
    kind: candidate.kind,
    name: bounded(candidate.name, NAME_LIMIT) || "Error",
    message: bounded(candidate.message, MESSAGE_LIMIT),
    ...(candidate.stack ? { stack: bounded(candidate.stack, STACK_LIMIT) } : {}),
  };
}

/** Identifies repeats of one error so a render loop cannot flood reports. */
export function rendererErrorKey(report: RendererErrorReport): string {
  const firstFrame = report.stack?.split("\n").find((line) => line.trimStart().startsWith("at ")) ?? "";
  return `${report.kind}\u0000${report.name}\u0000${report.message}\u0000${firstFrame.trim()}`;
}
