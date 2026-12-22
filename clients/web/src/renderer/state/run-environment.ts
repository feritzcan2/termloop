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
  setupCommands: 10,
  setupCommandBytes: 1_000,
} as const;

export const OPEN_NETWORK_NOTE = "Commands can reach the internet and this server's network. There is no list of allowed addresses yet.";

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
    const value = /^\d+$/.test(draft[key].trim()) ? Number(draft[key].trim()) : NaN;
    if (!(value >= min && value <= max)) return { ok: false, message: `${NUMBER_LABELS[key]}: write a whole number from ${min} to ${max}.` };
    numbers[key] = value;
  }
  if (numbers.commandTimeoutSeconds > numbers.totalSeconds) return { ok: false, message: "One command cannot take longer than the whole run." };
  const setupCommands = draft.setupCommands.split("\n").map((line) => line.trim()).filter(Boolean);
  if (setupCommands.length > RUN_ENVIRONMENT_LIMITS.setupCommands) return { ok: false, message: `At most ${RUN_ENVIRONMENT_LIMITS.setupCommands} setup commands fit.` };
  if (setupCommands.some((command) => new TextEncoder().encode(command).length > RUN_ENVIRONMENT_LIMITS.setupCommandBytes)) {
    return { ok: false, message: `A setup command can be at most ${RUN_ENVIRONMENT_LIMITS.setupCommandBytes} bytes long.` };
  }
  return { ok: true, value: { projectId, enabled: draft.enabled, image, network: draft.network, ...numbers, setupCommands } };
}

export function sameRunEnvironment(left: ProjectRunEnvironmentDto, right: ProjectRunEnvironmentDto): boolean {
  return left.projectId === right.projectId && left.enabled === right.enabled && left.image === right.image && left.network === right.network
    && left.memoryMb === right.memoryMb && left.cpus === right.cpus && left.commandTimeoutSeconds === right.commandTimeoutSeconds
    && left.totalSeconds === right.totalSeconds && left.setupCommands.length === right.setupCommands.length
    && left.setupCommands.every((command, index) => command === right.setupCommands[index]);
}
