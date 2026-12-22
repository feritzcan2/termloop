import type { ContainerRuntimeDto, ProjectRunEnvironmentDto } from "@termloop/contract/current";

/** How one Project's agents run commands, as the server has it, and whether
    the server could run any now. */
export type RunEnvironmentStatus = Readonly<{ configuration: ProjectRunEnvironmentDto; runtime: ContainerRuntimeDto }>;

export type RunEnvironmentResult<T> = Readonly<{ ok: true; value: T }> | Readonly<{ ok: false; message: string }>;

/** Everyone reads it; the daemon refuses `save` for a read-only device. */
export interface RunEnvironmentPort {
  read(projectId: string): Promise<RunEnvironmentResult<RunEnvironmentStatus>>;
  /** Saves `next`, unless the server no longer has `base`. */
  save(base: ProjectRunEnvironmentDto, next: ProjectRunEnvironmentDto): Promise<RunEnvironmentResult<ProjectRunEnvironmentDto>>;
}

/** The server's bounds, repeated so the form can say them. */
export const RUN_ENVIRONMENT_LIMITS = {
  memoryMb: [256, 65_536],
  cpus: [1, 32],
  commandTimeoutSeconds: [10, 3_600],
  totalSeconds: [300, 7_200],
  diskMb: [1_024, 524_288],
  setupCommands: 10,
  setupCommandBytes: 1_000,
  fixerAttemptsMax: [0, 5],
  protectedPaths: 100,
  protectedPathBytes: 200,
} as const;

export const OPEN_NETWORK_NOTE = "Commands can reach the internet and this server's network. There is no list of allowed addresses yet.";

/** Said wherever the disk budget is shown: it is watched, not enforced by the engine. */
export const DISK_BUDGET_NOTE = "The server measures it every few seconds and after each command, and stops a run that is over. It is a watchdog, not a hard quota: a run can use more for a few seconds, so leave free space on the server.";

/** The form's fields as typed. */
export type RunEnvironmentDraft = Readonly<{
  enabled: boolean;
  image: string;
  network: ProjectRunEnvironmentDto["network"];
  memoryMb: string;
  cpus: string;
  commandTimeoutSeconds: string;
  totalSeconds: string;
  /** One command per line. */
  setupCommands: string;
  /** One pattern per line; null when the server sent none, as an older one does. */
  protectedPaths: string | null;
  fixerAttemptsMax: string | null;
  /** Null when the server sent none, as an older one does. */
  workspaceStorage: "memory" | "disk" | null;
  diskMb: string | null;
}>;

export function runEnvironmentDraft(value: ProjectRunEnvironmentDto): RunEnvironmentDraft {
  return {
    enabled: value.enabled,
    image: value.image,
    network: value.network,
    memoryMb: String(value.memoryMb),
    cpus: String(value.cpus),
    commandTimeoutSeconds: String(value.commandTimeoutSeconds),
    totalSeconds: String(value.totalSeconds),
    setupCommands: value.setupCommands.join("\n"),
    protectedPaths: value.protectedPaths?.join("\n") ?? null,
    fixerAttemptsMax: value.fixerAttemptsMax === undefined ? null : String(value.fixerAttemptsMax),
    workspaceStorage: value.workspaceStorage ?? null,
    diskMb: value.diskMb === undefined ? null : String(value.diskMb),
  };
}

const NUMBER_LABELS = {
  memoryMb: "Memory",
  cpus: "CPUs",
  commandTimeoutSeconds: "Time per command",
  totalSeconds: "Time per run",
} as const;

/** What the draft would save, or what keeps it from being saved. A light
    check before anything is sent; the daemon validates strictly. */
export function runEnvironmentOf(projectId: string, draft: RunEnvironmentDraft): RunEnvironmentResult<ProjectRunEnvironmentDto> {
  const image = draft.image.trim();
  if (draft.enabled && !image) return { ok: false, message: "Name the container image commands run in." };
  const numbers = { memoryMb: 0, cpus: 0, commandTimeoutSeconds: 0, totalSeconds: 0 };
  for (const key of Object.keys(numbers) as (keyof typeof numbers)[]) {
    const [min, max] = RUN_ENVIRONMENT_LIMITS[key];
    const value = wholeNumber(draft[key]);
    if (!(value >= min && value <= max)) return { ok: false, message: `${NUMBER_LABELS[key]}: write a whole number from ${min} to ${max}.` };
    numbers[key] = value;
  }
  if (numbers.commandTimeoutSeconds > numbers.totalSeconds) return { ok: false, message: "One command cannot take longer than the whole run." };
  const setupCommands = draft.setupCommands.split("\n").map((line) => line.trim()).filter(Boolean);
  if (setupCommands.length > RUN_ENVIRONMENT_LIMITS.setupCommands) return { ok: false, message: `At most ${RUN_ENVIRONMENT_LIMITS.setupCommands} setup commands fit.` };
  if (setupCommands.some((command) => new TextEncoder().encode(command).length > RUN_ENVIRONMENT_LIMITS.setupCommandBytes)) {
    return { ok: false, message: `A setup command can be at most ${RUN_ENVIRONMENT_LIMITS.setupCommandBytes} bytes long.` };
  }
  const fixing: Pick<ProjectRunEnvironmentDto, "protectedPaths" | "fixerAttemptsMax"> = {};
  if (draft.protectedPaths !== null) {
    fixing.protectedPaths = draft.protectedPaths.split("\n").map((line) => line.trim()).filter(Boolean);
    if (fixing.protectedPaths.length > RUN_ENVIRONMENT_LIMITS.protectedPaths) return { ok: false, message: `At most ${RUN_ENVIRONMENT_LIMITS.protectedPaths} protected paths fit.` };
    if (fixing.protectedPaths.some((path) => new TextEncoder().encode(path).length > RUN_ENVIRONMENT_LIMITS.protectedPathBytes)) {
      return { ok: false, message: `A protected path can be at most ${RUN_ENVIRONMENT_LIMITS.protectedPathBytes} bytes long.` };
    }
  }
  if (draft.fixerAttemptsMax !== null) {
    const [min, max] = RUN_ENVIRONMENT_LIMITS.fixerAttemptsMax;
    const value = wholeNumber(draft.fixerAttemptsMax);
    if (!(value >= min && value <= max)) return { ok: false, message: `Fix attempts: write a whole number from ${min} to ${max}.` };
    fixing.fixerAttemptsMax = value;
  }
  const storage: Pick<ProjectRunEnvironmentDto, "workspaceStorage" | "diskMb"> = {};
  if (draft.workspaceStorage !== null) storage.workspaceStorage = draft.workspaceStorage;
  if (draft.diskMb !== null) {
    const [min, max] = RUN_ENVIRONMENT_LIMITS.diskMb;
    const value = wholeNumber(draft.diskMb);
    if (!(value >= min && value <= max)) return { ok: false, message: `Disk per run: write a whole number from ${min} to ${max}.` };
    storage.diskMb = value;
  }
  return { ok: true, value: { projectId, enabled: draft.enabled, image, network: draft.network, ...numbers, setupCommands, ...fixing, ...storage } };
}

function wholeNumber(typed: string): number {
  return /^\d+$/.test(typed.trim()) ? Number(typed.trim()) : NaN;
}

export function sameRunEnvironment(left: ProjectRunEnvironmentDto, right: ProjectRunEnvironmentDto): boolean {
  return left.projectId === right.projectId && left.enabled === right.enabled && left.image === right.image && left.network === right.network
    && left.memoryMb === right.memoryMb && left.cpus === right.cpus && left.commandTimeoutSeconds === right.commandTimeoutSeconds
    && left.totalSeconds === right.totalSeconds && sameLines(left.setupCommands, right.setupCommands)
    && left.fixerAttemptsMax === right.fixerAttemptsMax && sameLines(left.protectedPaths, right.protectedPaths)
    && left.workspaceStorage === right.workspaceStorage && left.diskMb === right.diskMb;
}

function sameLines(left: readonly string[] | undefined, right: readonly string[] | undefined): boolean {
  return left?.length === right?.length && (left ?? []).every((line, index) => line === right?.[index]);
}
