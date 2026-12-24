import type { ContainerEngineChangeDto, ContainerEngineResizeDto, ContainerAssistantDto, ContainerCapacityDto, ContainerEngineGetResult, ContainerEngineLimitsDto, ContainerEnginePointDto, ContainerEngineProjectDto, ContainerProposalDto, ContainerRunDto, ContainerSizingDto, SharedRunLimitsDto } from "@termloop/contract/current";
import { dockerRefusal, type DockerAnswer, type DockerPort, type ResizeAnswer, resizeRefusal } from "../../state/docker.js";
import type { HealthSpan } from "../../state/health.js";
import { FIXTURE_ADMIN } from "./fixture-data.js";

/** What the fixture's container engine is like, chosen with `?docker=`:
    - `ok` (default): enough for four heavy commands.
    - `tight`: commands wait, and the limit of a job is too low.
    - `limit`: Docker is big enough, and only the limit of a job is too low.
    - `tooSmall`: it ran out of memory.
    - `smallComputer`: too small, and the computer has little more to give.
    - `colima`: too small, in a virtual machine of another kind.
    - `linux`: the computer's own memory, which is too little.
    - `foreign`: too small, and containers of others run too.
    - `resizeFails`, `resizeStuck`: too small; setting its memory is taken
      back, or leaves Docker stopped.
    - `old`: too small, and the server cannot set it itself.
    - `resized`: the server set it an hour ago, and it is enough.
    - `new`: nothing was measured yet, and the engine does not answer.
    - `unused`: no Project uses containers.
    - `missing`: Docker is not installed.
    - `stopped`: Docker does not answer since an hour. */
const KINDS = ["ok", "tight", "limit", "tooSmall", "smallComputer", "colima", "linux", "foreign", "resizeFails", "resizeStuck", "old", "resized", "new", "unused", "missing", "stopped"] as const;
export type FixtureDocker = (typeof KINDS)[number];

export function parseFixtureDocker(value: string | null): FixtureDocker {
  return KINDS.find((kind) => kind === value) ?? "ok";
}

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
const GB = 1_024;
const DESKTOP = 7_936;

export function fixtureSizing(change: Partial<ContainerSizingDto> = {}): ContainerSizingDto {
  return {
    basis: "projectSize", perRunMb: 3_482, engineKind: "dockerDesktop", engineMemoryMb: DESKTOP, engineCpus: 8, computerMemoryMb: 32 * GB, runsAtOnce: 4, oneRunMb: 4 * GB, allRunsMb: 16 * GB, recommendedMb: 16 * GB, runsThatFit: 4, largerComputerNeeded: false,
    reasons: [{ code: "language", name: "Rust" }, { code: "language", name: "TypeScript" }, { code: "crates", count: 41 }, { code: "packages", count: 12 }, { code: "sourceSize", mb: 38 }],
    ...change,
  };
}

const MEASURED = { basis: "measured", reasons: [{ code: "measuredPeak", mb: 2_678, count: 12 }, { code: "proxy", mb: 64 }] } as const;

function sizingOf(kind: FixtureDocker): ContainerSizingDto {
  const measured = { ...MEASURED, reasons: [...MEASURED.reasons] };
  const { recommendedMb: _set, ...enough } = fixtureSizing(measured);
  switch (kind) {
    case "ok": case "resized": return { ...enough, engineMemoryMb: 16 * GB };
    case "smallComputer": return fixtureSizing({ ...measured, reasons: [{ code: "measuredPeak", mb: 3_686, count: 12 }], perRunMb: 4_710, engineMemoryMb: 4 * GB, computerMemoryMb: 16 * GB, recommendedMb: 9 * GB, runsThatFit: 1, largerComputerNeeded: true });
    case "colima": return fixtureSizing({ ...measured, engineKind: "virtualMachine" });
    case "linux": return { ...enough, engineKind: "nativeLinux", engineMemoryMb: 8 * GB, computerMemoryMb: 8 * GB, runsThatFit: 1, largerComputerNeeded: true };
    case "new": case "missing": case "stopped": { const { engineMemoryMb: _has, recommendedMb: _to, runsThatFit: _fit, ...rest } = fixtureSizing(); return { ...rest, engineKind: "unknown" }; }
    default: return fixtureSizing(measured);
  }
}

export function fixtureCapacity(kind: FixtureDocker, now: number): ContainerCapacityDto {
  const sizing = sizingOf(kind);
  const waited = { code: "waitedForMemory", projectIds: ["proj-payments", "proj-mobile"], count: 5, waitedMs: 12 * MINUTE, lastAtEpochMs: now - 12 * MINUTE, waitingNow: 1 } as const;
  const reasons = (...list: ContainerCapacityDto["reasons"]) => list;
  switch (kind) {
    case "unused": return { state: "unknown", reasons: [] };
    case "new": return { state: "unknown", reasons: [], sizing };
    case "missing": case "stopped": return { state: "unknown", reasons: [], sizing, runtime: DOWN[kind] };
    case "ok": case "resized": return { state: "ok", reasons: [], sizing };
    case "tight": return { state: "tight", sizing, reasons: reasons({ ...waited, projectIds: [...waited.projectIds] }, { code: "limitTooLow", projectIds: ["proj-mobile"], count: 3, limitMb: 2 * GB, neededMb: 3_174, lastAtEpochMs: now - 5 * HOUR }, { code: "diskLow", projectIds: [], freeDiskMb: 3_170 }) };
    case "limit": return { state: "tight", sizing, reasons: reasons({ code: "limitTooLow", projectIds: ["proj-payments"], count: 3, killedCount: 2, limitMb: 4 * GB, neededMb: 5.5 * GB, lastAtEpochMs: now - 2 * HOUR }) };
    case "smallComputer": return { state: "tooSmall", sizing, reasons: reasons({ code: "runDoesNotFit", projectIds: ["proj-payments"], neededMb: 4_710 }) };
    default: return { state: "tooSmall", sizing, reasons: reasons({ code: "killedForMemory", projectIds: ["proj-payments"], count: 2, lastAtEpochMs: now - 2 * HOUR }, { ...waited, projectIds: [...waited.projectIds] }) };
  }
}

/** What the server says of its container program in these. */
const DOWN = { missing: "programMissing", stopped: "engineNotAnswering" } as const;

const noise = (at: number, salt: number) => { const value = Math.sin(at / 7_919_000 + salt * 12.9898) * 43_758.5453; return value - Math.floor(value); };

/** Runs by day, hardly any at night, and nothing between them. */
function points(kind: FixtureDocker, span: HealthSpan, now: number, engine: number): ContainerEnginePointDto[] {
  const every = span === "day" ? 5 * MINUTE : 35 * MINUTE;
  const found: ContainerEnginePointDto[] = [];
  let ran = false;
  for (let at = now - (span === "day" ? DAY : 7 * DAY) + every; at <= now; at += every) {
    const slot = Math.floor(at / (40 * MINUTE));
    const day = Math.sin((at % DAY) / DAY * 2 * Math.PI - 1.6) > -.1;
    const runCount = at > now - 10 * MINUTE ? 2 : day ? Math.floor(noise(slot * 40 * MINUTE, 5) * (kind === "ok" || kind === "resized" ? 5 : 3.4)) : 0;
    if (runCount || ran) found.push({ atEpochMs: at, runCount, engineMemoryMb: engine, memoryUsedMb: runCount ? Math.round(Math.min(engine * .985, runCount * (1_150 + 1_500 * noise(at, 6)))) : 0 });
    ran = runCount > 0;
  }
  return found;
}

function runsOf(kind: FixtureDocker, now: number): ContainerRunDto[] {
  const image = "termloop-env/node-rust:4f1c9a";
  const run = (id: string, title: string, ago: number, took: number | null, peak: number | undefined, outcome: string | undefined, change: Partial<ContainerRunDto> = {}): ContainerRunDto => ({
    id, kind: "run", projectId: "proj-payments", title, run: { kind: "check", id: "run-01" }, startedAtEpochMs: now - ago, ...(took === null ? {} : { finishedAtEpochMs: now - ago + took }), ...(outcome ? { outcome } : {}),
    image, memoryLimitMb: 5_888, expectedMb: 3_482, ...(peak === undefined ? {} : { memoryPeakMb: peak }), cpuLimit: 4, engineMemoryMb: DESKTOP, commandCount: 6, ...change,
  });
  const small = kind !== "ok" && kind !== "resized";
  const waits = small && kind !== "limit";
  return [
    run("c-01", "Retry webhook delivery with jitter", 3 * MINUTE, null, 1_920, undefined),
    run("c-02", "Deep-link push notifications to the order screen", 11 * MINUTE, null, 1_434, undefined, { projectId: "proj-mobile", memoryLimitMb: 2_048, run: { kind: "fix", id: "run-02" }, ...(waits ? { waitingSinceEpochMs: now - 2 * MINUTE, waitedMs: 5 * MINUTE + 20_000, waitReason: "engineMemory" } : {}) }),
    run("c-03", "Expose payout schedule in the merchant API", 25 * MINUTE, 4 * MINUTE + 12_000, 2_610, "blocked", { run: { kind: "check", id: "run-03" }, ...(waits ? { waitedMs: 2 * MINUTE, waitReason: "engineMemory" } : {}) }),
    run("c-04", "Charge cross-border fees per transaction", 2 * HOUR, 2 * MINUTE, kind === "limit" ? 4 * GB : small ? 4_940 : 2_310, "passed", { ...(small ? { killedForMemory: true } : {}), ...(kind === "limit" ? { memoryLimitMb: 4 * GB } : {}) }),
    { id: "c-05", kind: "cacheWarmUp", projectId: "proj-payments", startedAtEpochMs: now - 3 * HOUR, finishedAtEpochMs: now - 3 * HOUR + 42_000, outcome: "succeeded", image, memoryLimitMb: 5_888, memoryPeakMb: 640, commandCount: 2 },
    run("c-06", "Queue order edits while offline", 3 * HOUR + 10 * MINUTE, 51_000, 1_980, "passed", { projectId: "proj-mobile", memoryLimitMb: 2_048, run: { kind: "check", id: "run-06" }, ...(waits ? { waitedMs: 40_000, waitReason: "engineMemory" } : {}) }),
    { id: "c-07", kind: "setUp", projectId: "proj-checkout", startedAtEpochMs: now - 6 * HOUR, finishedAtEpochMs: now - 6 * HOUR + 8 * MINUTE, outcome: "failed", image, memoryLimitMb: 6_144, memoryPeakMb: 1_210, commandCount: 5 },
    run("c-08", "Round settlement totals with banker's rounding", DAY + 2 * HOUR, 3 * MINUTE, undefined, "interrupted"),
    ...Array.from({ length: 8 }, (_, index) => run(`c-1${index}`, ["List paused payouts too", "Read the exchange rate once a day", "Export settlements as CSV", "Search payments by order number"][index % 4]!, DAY + (4 + 5 * index) * HOUR, (2 + index) * MINUTE, 1_700 + 118 * index, index % 3 ? "passed" : "pushed")),
  ];
}

export function fixtureEngine(kind: FixtureDocker, span: HealthSpan, now: number): ContainerEngineGetResult {
  const capacity = fixtureCapacity(kind, now);
  const { sizing } = capacity;
  if (!sizing) return { nowEpochMs: now, capacity, points: [], projects: [], runs: [] };
  const project = (projectId: string, limitMb: number, own: ContainerSizingDto, measuredRunCount: number): ContainerEngineProjectDto => ({ projectId, limitMb, expectedMb: own.perRunMb, measuredRunCount, sizing: own });
  const guess = fixtureSizing({ perRunMb: 2_304, reasons: [{ code: "language", name: "TypeScript" }, { code: "packages", count: 3 }] });
  if (kind === "stopped") {
    const since = now - HOUR;
    return { nowEpochMs: now, capacity, points: [...points(kind, span, now, DESKTOP).filter(({ atEpochMs }) => atEpochMs < since), { atEpochMs: since, runCount: 0, memoryUsedMb: 0 }], projects: [project("proj-payments", 5_888, sizing, 12)], runs: runsOf("ok", now).filter((run) => run.startedAtEpochMs < since) };
  }
  if (kind === "new" || kind === "missing") return { nowEpochMs: now, capacity, points: [], projects: [project("proj-payments", 5_888, sizing, 0)], runs: [] };
  return {
    nowEpochMs: now, capacity, points: points(kind, span, now, sizing.engineMemoryMb!), runs: runsOf(kind, now),
    projects: [
      project("proj-checkout", 5_888, guess, 0), project("proj-payments", 5_888, sizing, 12),
      project("proj-mobile", 5_888, fixtureSizing({ basis: "measured", perRunMb: kind === "tight" ? 3_174 : 1_843, reasons: [{ code: "measuredPeak", mb: kind === "tight" ? 2_046 : 1_434, count: 7 }] }), 7),
    ],
  };
}

const LIMITS: ContainerProposalDto = { id: "docker-limits", title: "Lower the memory limit of a job", kind: "limits", projectId: "proj-payments", state: "open", stale: false, limits: { memoryMb: 4 * GB, jobsAtOnce: 3 }, before: { memoryMb: 5_888, jobsAtOnce: 4 } };
const WARM: ContainerProposalDto = { id: "docker-warm", title: "Fill the dependency cache of Payments API again", kind: "warmCache", projectId: "proj-payments", state: "open", stale: false };
const SET_UP: ContainerProposalDto = { id: "docker-setup", title: "Set up Checkout again", kind: "setUp", projectId: "proj-checkout", state: "open", stale: false };
const RESIZE: ContainerProposalDto = { id: "docker-resize", title: "Give Docker 16 GB", kind: "resizeEngine", projectId: "proj-payments", state: "open", stale: false, engineMemoryBeforeMb: 8 * GB, engineMemoryMb: 16 * GB };
const MOVED: ContainerProposalDto = { ...LIMITS, id: "docker-moved" };

const REPLY = "Docker has 7.8 GB, and the heaviest command of Payments API needs 3.4 GB: the highest peak in 12 measured runs was 2.6 GB. Two of them fit at once, so in the last week commands of five runs waited, 12 minutes in all.\n\nSetting Docker to 16 GB ends that. Until then, a lower limit for every job keeps one command from using what another needs.\n\nI could not see what else runs on this computer.";

/** Containers of others in `foreign`. */
const FOREIGN = ["postgres-dev", "redis-cache"];

/** How long each step takes here, one after the other. */
const STEPS = [["waitingForRuns", 12_000], ["stopping", 5_000], ["starting", 5_000], ["checking", 4_000], ["takingBack", 6_000]] as const;

/** Setting the memory, played by the clock. */
function fixtureResize(kind: FixtureDocker, now: () => number) {
  const possible = ["ok", "tight", "limit", "tooSmall", "smallComputer", "foreign", "resizeFails", "resizeStuck", "resized"].includes(kind);
  const done = (id: string, ago: number, change: Partial<ContainerEngineChangeDto> = {}): ContainerEngineChangeDto => ({ id, state: "succeeded", fromMb: 8 * GB, toMb: 16 * GB, requestedBy: FIXTURE_ADMIN, startedAtEpochMs: now() - ago, finishedAtEpochMs: now() - ago + 3 * MINUTE, ...change });
  let currentMb = kind === "ok" || kind === "resized" ? 16 * GB : kind === "smallComputer" ? 4 * GB : 8 * GB;
  let previousMb = kind === "resized" ? 8 * GB : undefined;
  let history = kind === "resized" ? [done("change-2", HOUR), done("change-1", 3 * HOUR, { state: "cancelled" })] : [];
  let work: ContainerEngineChangeDto | undefined;
  const end = (change: Partial<ContainerEngineChangeDto>) => { history = [{ ...work!, finishedAtEpochMs: now(), ...change }, ...history]; work = undefined; };
  const read = (): ContainerEngineResizeDto => {
    const fails = kind === "resizeFails" || kind === "resizeStuck";
    let change: ContainerEngineChangeDto | undefined;
    if (work) {
      let left = now() - work.startedAtEpochMs;
      const step = STEPS.slice(0, fails ? 5 : 4).find(([, takes]) => (left -= takes) < 0)?.[0];
      if (step) change = { ...work, step, ...(step === "waitingForRuns" ? { runsLeft: 2, waitsUntilEpochMs: work.startedAtEpochMs + 30 * MINUTE, canCancel: true } : {}) };
      else if (fails) end(kind === "resizeFails" ? { state: "takenBack", failure: "wrongMemory" } : { state: "failed", failure: "dockerDidNotStart" });
      else { previousMb = work.fromMb; currentMb = work.toMb; end({ state: "succeeded" }); }
    }
    return {
      possible, history, ...(possible ? { currentMb, maximumMb: kind === "smallComputer" ? 9 * GB : 24 * GB } : { problem: kind === "old" ? "dockerTooOld" : kind === "new" || kind === "missing" || kind === "stopped" ? "engineNotAnswering" : "notDockerDesktop" }),
      ...(previousMb === undefined ? {} : { previousMb }), ...(change ? { change } : {}),
    };
  };
  const refuse = (refusal: Parameters<typeof resizeRefusal>[0]): ResizeAnswer => ({ ok: false, message: resizeRefusal(refusal)! });
  return {
    read,
    /** What there is once it was set to something else. */
    kind: (): FixtureDocker => currentMb >= 16 * GB && kind !== "resized" ? "ok" : kind,
    start: (toMb: number, confirmed: readonly string[] = []): ResizeAnswer => {
      if (read().change) return refuse("alreadyWorking");
      if (kind === "foreign" && confirmed.join() !== FOREIGN.join()) return { ...refuse("otherContainers"), otherContainers: { count: FOREIGN.length, names: [...FOREIGN] } };
      work = { id: `change-${now()}`, state: "working", fromMb: currentMb, toMb, requestedBy: FIXTURE_ADMIN, startedAtEpochMs: now() };
      return { ok: true, value: read() };
    },
    cancel: (changeId: string): ResizeAnswer => {
      const { change } = read();
      if (change?.id !== changeId) return refuse("notRunning");
      if (!change.canCancel) return refuse("tooLate");
      end({ state: "cancelled" });
      return { ok: true, value: read() };
    },
  };
}

/** The agent answers everything the same way and proposes limits; "cache" and
    "set up" in the question get the other two proposals, "docker" one
    that sets its memory, "moved" one that is refused because the limits
    changed since, and "fail" no answer. */
export function fixtureDocker(kind: FixtureDocker, now: () => number, answerAfterMs = 2_500): DockerPort {
  let talk: ContainerAssistantDto = { messages: [] };
  let next = 1;
  const resize = fixtureResize(kind, now);
  let limits: SharedRunLimitsDto = { memoryMb: kind === "limit" ? 4 * GB : 5_888, cpus: 4, diskMb: 40 * GB, commandTimeoutSeconds: 1_800, totalSeconds: 3_600, jobsAtOnce: 4 };
  let isDefault = kind !== "limit";
  const setLimits = (change: Partial<SharedRunLimitsDto>): ContainerEngineLimitsDto => { limits = { ...limits, ...change }; isDefault = false; return standing(); };
  const standing = (): ContainerEngineLimitsDto => ({ current: limits, isDefault, ...(kind === "new" || kind === "missing" || kind === "stopped" ? {} : { memoryMaxMb: (resize.kind() === "ok" || kind === "resized" ? 12 : 6) * GB, cpusMax: 7 }) });
  const put = (value: ContainerAssistantDto): DockerAnswer => { talk = value; return { ok: true, value }; };
  const refuse = (refusal: Parameters<typeof dockerRefusal>[0]): DockerAnswer => ({ ok: false, message: dockerRefusal(refusal, ""), standing: talk });
  const decide = (proposalId: string, state: "applied" | "discarded", confirmed?: readonly string[]): DockerAnswer => {
    const { proposal } = talk;
    if (proposal?.id !== proposalId || proposal.state !== "open") return refuse("notOpen");
    if (state === "applied" && proposal.id === MOVED.id) {
      put({ ...talk, proposal: { ...proposal, stale: true } });
      return refuse("movedOn");
    }
    if (state === "applied" && proposal.engineMemoryMb !== undefined) {
      const started = resize.start(proposal.engineMemoryMb, confirmed);
      if (!started.ok) return { ...started, standing: talk };
    }
    if (state === "applied" && proposal.limits) setLimits(proposal.limits);
    return { ...put({ ...talk, proposal: { ...proposal, state } }), ...(state === "applied" && proposal.kind === "setUp" ? { setUpProjectId: proposal.projectId } : {}) };
  };
  return {
    capacity: async () => ({ ok: true, value: (resize.read(), fixtureCapacity(resize.kind(), now())) }),
    get: async (span) => {
      const state = resize.read();
      return { ok: true, value: { ...fixtureEngine(resize.kind(), span, now()), resize: state, limits: standing() } };
    },
    resize: async (memoryMb, confirmed) => resize.start(memoryMb, confirmed),
    resizeCancel: async (changeId) => resize.cancel(changeId),
    setLimits: async (next) => ({ ok: true, value: setLimits(next) }),
    assistant: async () => ({ ok: true, value: talk }),
    send: async (text) => {
      if (talk.turn?.state === "working") return refuse("busy");
      const id = `m-${next++}`;
      setTimeout(() => {
        if (talk.turn?.messageId !== id || talk.turn.state !== "working") return;
        if (/fail/i.test(text)) return void put({ ...talk, turn: { ...talk.turn, state: "failed", failure: "agentUnavailable" } });
        const proposal = /cache/i.test(text) ? WARM : /set.?up/i.test(text) ? SET_UP : /moved/i.test(text) ? MOVED : /docker/i.test(text) ? RESIZE : LIMITS;
        put({ messages: [...talk.messages, { id: `m-${next++}`, author: "assistant", text: REPLY, sentAtEpochMs: now(), proposalId: proposal.id }], turn: { ...talk.turn, state: "answered" }, proposal });
      }, answerAfterMs);
      return put({ ...talk, messages: [...talk.messages, { id, author: "admin", actor: FIXTURE_ADMIN, text, sentAtEpochMs: now() }], turn: { id: `turn-${id}`, messageId: id, state: "working", startedAtEpochMs: now() } });
    },
    cancel: async (turnId) => talk.turn?.id === turnId && talk.turn.state === "working" ? put({ ...talk, turn: { ...talk.turn, state: "cancelled" } }) : refuse("notRunning"),
    apply: async (proposalId, confirmed) => decide(proposalId, "applied", confirmed),
    discard: async (proposalId) => decide(proposalId, "discarded"),
    clear: async () => put({ messages: [] }),
  };
}
