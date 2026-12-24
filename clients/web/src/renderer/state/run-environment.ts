import type { ContainerAllowListDto, ContainerRuntimeDto, ProjectRunCacheDto, ProjectRunCacheWarmRefusal, ProjectRunCacheWarmUpOutcome, ProjectRunEnvironmentDetectResult, ProjectRunEnvironmentDto, ProjectRunEnvironmentSetUpDto, ProjectRunEnvironmentSetUpResult } from "@termloop/contract/current";
import { cleanLine } from "../model/untrusted.js";

/** How one Project's agents run commands, as the server has it, and whether
    the server could run any now. */
export type RunEnvironmentStatus = Readonly<{ configuration: ProjectRunEnvironmentDto; runtime: ContainerRuntimeDto; cache?: ProjectRunCacheDto; /** The newest setup by button. */ setUp?: ProjectRunEnvironmentSetUpDto }>;

export type RunEnvironmentResult<T> = Readonly<{ ok: true; value: T }> | Readonly<{ ok: false; message: string }>;

/** Everyone reads it; the daemon refuses the rest for a read-only device. */
export interface RunEnvironmentPort {
  read(projectId: string): Promise<RunEnvironmentResult<RunEnvironmentStatus>>;
  /** Saves `next`, unless the server no longer has `base`. */
  save(base: ProjectRunEnvironmentDto, next: ProjectRunEnvironmentDto): Promise<RunEnvironmentResult<ProjectRunEnvironmentDto>>;
  /** Starts filling the Project's dependency cache in the background. */
  warmCache(projectId: string): Promise<RunEnvironmentResult<null>>;
  /** Looks at what the repository needs; null on a server that cannot. */
  detect(projectId: string): Promise<RunEnvironmentResult<ProjectRunEnvironmentDetectResult | null>>;
  /** Sets up exactly the proposal with this hash. */
  setUp(projectId: string, proposalHash: string): Promise<RunEnvironmentResult<ProjectRunEnvironmentSetUpResult>>;
  cancelSetUp(projectId: string): Promise<RunEnvironmentResult<ProjectRunEnvironmentSetUpResult>>;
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
  allowedHosts: 50,
  allowedHostBytes: 253,
} as const;

export const OPEN_NETWORK_NOTE = "Commands can reach the internet and this server's network.";

/** What an allow-list does and does not promise. */
export const ALLOW_LIST_NOTE = "HTTP and HTTPS to the hosts you name, through a proxy of the run's own; nothing else has a route. The proxy checks host names only, so code in a run can still send data to any address on an allowed host.";

/** What an admin must do before an allow-list works, or null when it does. */
export function allowListProblem(state: ContainerAllowListDto | undefined): string | null {
  switch (state?.state) {
    case "available": case undefined: return null;
    case "proxyImageMissing": return `The proxy image is not on the server, and TermLoop never downloads it. Runs with allowed hosts wait until an admin pulls ${cleanLine(state.proxyImage, 255)} there.`;
    default: return "This server's container engine cannot limit a run to allowed hosts. It needs Docker 28 or newer. Runs with allowed hosts wait.";
  }
}

/** Said wherever the disk budget is shown: it is watched, not enforced by the engine. */
export const DISK_BUDGET_NOTE = "The server measures it every few seconds and after each command, and stops a run that is over. It is a watchdog, not a hard quota: a run can use more for a few seconds, so leave free space on the server.";

/** How the package managers find the cache. The daemon knows none of them. */
export const CACHE_EXAMPLES: readonly Readonly<{ tool: string; warmUp: string; run: string; note?: string }>[] = [
  { tool: "npm", warmUp: "npm ci --cache /cache/npm", run: "npm ci --cache /cache/npm --prefer-offline" },
  { tool: "pnpm", warmUp: "pnpm install --frozen-lockfile --store-dir /cache/pnpm/store --cache-dir /cache/pnpm/meta", run: "pnpm install --frozen-lockfile --prefer-offline --store-dir ~/cache/pnpm/store --cache-dir ~/cache/pnpm/meta", note: "needs the writable copy" },
  { tool: "NuGet", warmUp: "NUGET_PACKAGES=/cache/nuget dotnet restore", run: "NUGET_FALLBACK_PACKAGES=/cache/nuget dotnet restore" },
  { tool: "Maven", warmUp: "mvn -B -Dmaven.repo.local=/cache/maven package", run: "mvn -B -Dmaven.repo.local.tail=/cache/maven package", note: "3.9 or newer; older ones use the writable copy with -Dmaven.repo.local=$HOME/cache/maven" },
  { tool: "Gradle", warmUp: "GRADLE_USER_HOME=/cache/gradle ./gradlew build", run: "GRADLE_RO_DEP_CACHE=/cache/gradle/caches ./gradlew build" },
];

const JAVA_PROXY = "-Dhttp.proxyHost=termloop-proxy -Dhttp.proxyPort=3128 -Dhttps.proxyHost=termloop-proxy -Dhttps.proxyPort=3128";
/** Common tools that ignore the proxy variables. The daemon knows none of them. */
export const PROXY_EXAMPLES: readonly Readonly<{ tool: string; setting: string }>[] = [
  { tool: "Java and Gradle", setting: `export JAVA_TOOL_OPTIONS="${JAVA_PROXY}"` },
  { tool: "Maven", setting: "echo '<settings><proxies><proxy><protocol>http</protocol><host>termloop-proxy</host><port>3128</port></proxy></proxies></settings>' > ~/maven.xml, then mvn -s ~/maven.xml" },
  { tool: "Node.js fetch", setting: "export NODE_USE_ENV_PROXY=1" },
];

const WARM_REFUSALS: Readonly<Record<ProjectRunCacheWarmRefusal, string>> = {
  runEnvironmentMissing: "Turn the run environment on and save it first.",
  noWarmUpCommands: "Save at least one warm-up command first.",
  branchNotTracked: "The Project does not track the branch the warm-up should run at. Choose another one, or connect a pull request source.",
  alreadyWarming: "The cache is being warmed already.",
  evaluationCapacity: "Every place for a run is taken on the server. Try again when one has ended.",
  engineMemory: "Docker has no memory free for it now. Try again when a run has ended.",
  containerRuntimeUnavailable: "This server cannot run containers now.",
};

/** Null for a reason this client does not know. */
export function warmRefusal(reason: string | undefined): string | null {
  return reason !== undefined && Object.hasOwn(WARM_REFUSALS, reason) ? WARM_REFUSALS[reason as ProjectRunCacheWarmRefusal] : null;
}

const WARM_UP_OUTCOMES: Readonly<Record<ProjectRunCacheWarmUpOutcome, string>> = {
  succeeded: "succeeded",
  commandFailed: "failed: a command did not succeed",
  workspaceFailed: "failed: the branch could not be checked out on the server",
  configurationChanged: "was not used: the run environment was changed while it ran",
  containerRuntimeUnavailable: "failed: the server cannot run containers",
  runImageMissing: "failed: the container image is not on the server; an admin must pull it",
  runContainerFailed: "failed: its container could not be started",
  runDiskLimit: "was stopped: it used more disk than allowed",
  runNetworkUnavailable: "failed: the server's container engine cannot limit it to its allowed hosts",
  runProxyImageMissing: "failed: the proxy image is not on the server; an admin must pull it",
  runProxyFailed: "failed: the proxy for its allowed hosts could not be started",
};

export function warmUpOutcome(outcome: ProjectRunCacheWarmUpOutcome): string {
  return WARM_UP_OUTCOMES[outcome] ?? "ended in a way this dashboard does not know";
}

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
  /** One command per line; null, like the three after it, when the server sent none. */
  warmUpCommands: string | null;
  warmUpNetwork: ProjectRunEnvironmentDto["network"] | null;
  /** Empty for the first tracked branch. */
  warmUpBranch: string | null;
  cacheCopy: boolean | null;
  /** One host per line; null, as is the next, when the server sent none. */
  allowedHosts: string | null;
  warmUpAllowedHosts: string | null;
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
    warmUpCommands: value.warmUpCommands?.join("\n") ?? null,
    warmUpNetwork: value.warmUpNetwork ?? null,
    warmUpBranch: value.warmUpBranch ?? null,
    cacheCopy: value.cacheCopy ?? null,
    allowedHosts: value.allowedHosts?.join("\n") ?? null,
    warmUpAllowedHosts: value.warmUpAllowedHosts?.join("\n") ?? null,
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
  const setupCommands = lines(draft.setupCommands);
  const setupProblem = commandsProblem("setup", setupCommands);
  if (setupProblem) return { ok: false, message: setupProblem };
  const fixing: Pick<ProjectRunEnvironmentDto, "protectedPaths" | "fixerAttemptsMax"> = {};
  if (draft.protectedPaths !== null) {
    fixing.protectedPaths = lines(draft.protectedPaths);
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
  const cache: Pick<ProjectRunEnvironmentDto, "warmUpCommands" | "warmUpNetwork" | "warmUpBranch" | "cacheCopy"> = {};
  if (draft.warmUpCommands !== null) {
    cache.warmUpCommands = lines(draft.warmUpCommands);
    const problem = commandsProblem("warm-up", cache.warmUpCommands);
    if (problem) return { ok: false, message: problem };
  }
  if (draft.warmUpNetwork !== null) cache.warmUpNetwork = draft.warmUpNetwork;
  if (draft.warmUpBranch !== null) cache.warmUpBranch = draft.warmUpBranch;
  // Only a run on disk has room for a copy.
  if (draft.cacheCopy !== null) cache.cacheCopy = draft.cacheCopy && draft.workspaceStorage === "disk";
  const hosts: Pick<ProjectRunEnvironmentDto, "allowedHosts" | "warmUpAllowedHosts"> = {};
  for (const [key, inUse, what] of [
    ["allowedHosts", draft.network === "allowList", "Allowed hosts"],
    ["warmUpAllowedHosts", draft.warmUpNetwork === "allowList" && Boolean(cache.warmUpCommands?.length), "Allowed hosts of the warm-up"],
  ] as const) {
    const typed = draft[key];
    if (typed === null) continue;
    const list = lines(typed).map((host) => host.toLowerCase());
    if (inUse && !list.length) return { ok: false, message: `${what}: name at least one host, or choose no network.` };
    if (list.length > RUN_ENVIRONMENT_LIMITS.allowedHosts) return { ok: false, message: `${what}: at most ${RUN_ENVIRONMENT_LIMITS.allowedHosts} fit.` };
    const wrong = list.find((host) => host.length > RUN_ENVIRONMENT_LIMITS.allowedHostBytes || !/^(\*\.[a-z0-9-]+\.)?[a-z0-9-]+(\.[a-z0-9-]+)*$/.test(host));
    if (wrong !== undefined) return { ok: false, message: `${what}: write names such as registry.npmjs.org or *.example.com, without https://, a port or a path. "${cleanLine(wrong, 60)}" is none.` };
    hosts[key] = list;
  }
  return { ok: true, value: { projectId, enabled: draft.enabled, image, network: draft.network, ...numbers, setupCommands, ...fixing, ...storage, ...cache, ...hosts } };
}

function lines(typed: string): string[] {
  return typed.split("\n").map((line) => line.trim()).filter(Boolean);
}

function commandsProblem(kind: string, commands: readonly string[]): string | null {
  if (commands.length > RUN_ENVIRONMENT_LIMITS.setupCommands) return `At most ${RUN_ENVIRONMENT_LIMITS.setupCommands} ${kind} commands fit.`;
  return commands.some((command) => new TextEncoder().encode(command).length > RUN_ENVIRONMENT_LIMITS.setupCommandBytes)
    ? `A ${kind} command can be at most ${RUN_ENVIRONMENT_LIMITS.setupCommandBytes} bytes long.` : null;
}

function wholeNumber(typed: string): number {
  return /^\d+$/.test(typed.trim()) ? Number(typed.trim()) : NaN;
}

export function sameRunEnvironment(left: ProjectRunEnvironmentDto, right: ProjectRunEnvironmentDto): boolean {
  return left.projectId === right.projectId && left.enabled === right.enabled && left.image === right.image && left.network === right.network
    && left.memoryMb === right.memoryMb && left.cpus === right.cpus && left.commandTimeoutSeconds === right.commandTimeoutSeconds
    && left.totalSeconds === right.totalSeconds && sameLines(left.setupCommands, right.setupCommands)
    && left.fixerAttemptsMax === right.fixerAttemptsMax && sameLines(left.protectedPaths, right.protectedPaths)
    && left.workspaceStorage === right.workspaceStorage && left.diskMb === right.diskMb
    && sameLines(left.warmUpCommands, right.warmUpCommands) && left.warmUpNetwork === right.warmUpNetwork
    && left.warmUpBranch === right.warmUpBranch && left.cacheCopy === right.cacheCopy
    && sameLines(left.allowedHosts, right.allowedHosts) && sameLines(left.warmUpAllowedHosts, right.warmUpAllowedHosts);
}

function sameLines(left: readonly string[] | undefined, right: readonly string[] | undefined): boolean {
  return left?.length === right?.length && (left ?? []).every((line, index) => line === right?.[index]);
}
