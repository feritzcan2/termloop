import type { ServerHealthGetResult, ServerHealthMeasureDto, ServerHealthPointDto, ServerHealthWorkFoldersDto } from "@termloop/contract/current";
import type { HealthPort, HealthSpan } from "../../state/health.js";

/** What the fixture's server is like, chosen with `?health=`:
    - `steady` (default): nothing grows and nothing was left behind.
    - `leaking`: its memory keeps climbing and runs left things behind.
    - `new`: started a few minutes ago, and its Docker does not answer. */
export type FixtureHealth = "steady" | "leaking" | "new";

export function parseFixtureHealth(value: string | null): FixtureHealth {
  return value === "leaking" || value === "new" ? value : "steady";
}

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
const MB = 1_000_000;
const GB = 1_000 * MB;

/** The same for the same moment, so a picture can be taken twice. */
const noise = (at: number, salt: number) => { const value = Math.sin(at / 7_919_000 + salt * 12.9898) * 43_758.5453; return value - Math.floor(value); };

export function fixtureHealth(kind: FixtureHealth, span: HealthSpan, now: number): ServerHealthGetResult {
  const leaking = kind === "leaking";
  const restart = now - (leaking ? 20 * HOUR : 4 * DAY);
  const since = kind === "new" ? now - 25 * MINUTE : now - 7 * DAY;
  const length = span === "day" ? DAY : 7 * DAY;
  const every = length / 288;
  const step = kind === "new" ? MINUTE : every;
  const points: ServerHealthPointDto[] = [];
  for (let at = Math.max(since, now - length + step); at <= now; at += step) {
    const up = (at < restart ? Math.max(0, 30 + (at - restart) / HOUR / 5) : (at - restart) / HOUR);
    // Agents work by day and hardly at night.
    const busy = kind === "new" ? .3 : Math.max(0, Math.sin((at % DAY) / DAY * 2 * Math.PI - 1.6)) * (.6 + .4 * noise(at, 1));
    points.push({
      atEpochMs: Math.round(at),
      serverMemoryBytes: Math.round((168 + (leaking ? 9.5 * up : Math.min(up, 3) * 4) + 9 * noise(at, 2)) * MB),
      agentMemoryBytes: Math.round((busy * 5_200 + (leaking && at > restart ? 640 : 0)) * MB),
      agentProcessCount: Math.round(busy * 34) + (leaking && at > restart ? 3 : 0),
      openFileCount: Math.round(92 + busy * 40 + 6 * noise(at, 3)),
      ...(Math.floor(at / (15 * MINUTE)) !== Math.floor((at - step) / (15 * MINUTE)) ? { stateDirectoryBytes: Math.round((leaking ? 31.2 - (now - at) / DAY * 1.9 : 18.4) * GB) } : {}),
      diskFreeBytes: Math.round((412 - (leaking ? (at - since) / DAY * 2.1 : 0) - busy) * GB),
      memoryFreeBytes: Math.round((21 - busy * 6 - noise(at, 4)) * GB),
    });
  }
  const newest = (measure: ServerHealthMeasureDto["measure"], trend: ServerHealthMeasureDto["trend"], change?: number, over?: number): ServerHealthMeasureDto => {
    const point = [...points].reverse().find((value) => value[measure] !== undefined);
    return {
      measure, trend: kind === "new" ? "notEnoughHistory" : trend,
      ...(point ? { value: point[measure]!, atEpochMs: point.atEpochMs } : {}),
      ...(change !== undefined && over !== undefined && kind !== "new" ? { change, sinceEpochMs: now - over } : {}),
    };
  };
  return {
    nowEpochMs: now,
    serverStartedAtEpochMs: kind === "new" ? since : restart,
    points,
    restartsAtEpochMs: kind !== "new" && restart > now - length ? [restart] : [],
    measures: [
      leaking ? newest("serverMemoryBytes", "rising", 112 * MB, 12 * HOUR) : newest("serverMemoryBytes", "steady", MB, DAY),
      leaking ? newest("agentMemoryBytes", "changed", 640 * MB, 20 * HOUR) : newest("agentMemoryBytes", "steady", 0, DAY),
      newest("agentProcessCount", "steady", leaking ? 3 : 0, DAY),
      newest("openFileCount", "steady", 2, DAY),
      leaking ? newest("stateDirectoryBytes", "rising", 11.4 * GB, 6 * DAY) : newest("stateDirectoryBytes", "steady", 0, DAY),
      leaking ? newest("diskFreeBytes", "changed", -2.1 * GB, DAY) : newest("diskFreeBytes", "steady", 0, DAY),
      newest("memoryFreeBytes", "steady", 0, DAY),
    ],
    leftBehind: {
      items: !leaking ? [] : [
        { kind: "checkout", name: "teams-repositories/acme/old-storefront", bytes: Math.round(1.84 * GB), sinceEpochMs: now - 3 * DAY },
        { kind: "processes", name: "node, esbuild", count: 3, bytes: 640 * MB, sinceEpochMs: now - 14 * HOUR, title: "Expose payout schedule in the merchant API", projectId: "proj-payments", run: { kind: "fix", id: "run-07" } },
        { kind: "container", name: "termloop-run-5d0c1f7a2b", sinceEpochMs: now - 2 * HOUR, title: "The receipts list is empty after a sign-out", projectId: "proj-mobile" },
        { kind: "network", name: "termloop-run-5d0c1f7a2b-net", sinceEpochMs: now - 2 * HOUR, title: "The receipts list is empty after a sign-out", projectId: "proj-mobile" },
      ],
      notChecked: kind === "new" ? ["containers"] : [],
      checkedAtEpochMs: now - 3 * MINUTE,
    },
    workFolders: fixtureWorkFolders(kind, now),
  };
}

function fixtureWorkFolders(kind: FixtureHealth, now: number): ServerHealthWorkFoldersDto[] {
  const unused = (projectId: string, repositoryBytes?: number): ServerHealthWorkFoldersDto => ({
    projectId, placeCount: 2, busy: [], waitingCount: 0, everUsed: false, ...(repositoryBytes && kind !== "new" ? { repositoryBytes } : {}),
  });
  const others = ["proj-infra", "proj-billing", "proj-checkout", "proj-orders", "proj-search", "proj-notify", "proj-ledger", "proj-mailer"].map((id) => unused(id));
  if (kind === "new") return ["proj-payments", "proj-mobile", "proj-storefront", "proj-catalog"].map((id) => unused(id)).concat(others);
  return [
    {
      projectId: "proj-payments", placeCount: 2, waitingCount: 3, everUsed: true, placesBytes: 2_140 * MB, repositoryBytes: 486 * MB,
      busy: [
        { sinceEpochMs: now - 4 * MINUTE, step: "PR review", title: "Retry webhook delivery with jitter", run: { kind: "check", id: "run-01" } },
        { sinceEpochMs: now - 40_000, cacheWarmUp: true },
      ],
    },
    {
      projectId: "proj-mobile", placeCount: 2, waitingCount: 0, everUsed: true, placesBytes: 3.6 * GB, repositoryBytes: 1.2 * GB,
      busy: [{ sinceEpochMs: now - 11 * MINUTE, step: "PR review", title: "Deep-link push notifications to the order screen", run: { kind: "fix", id: "run-02" } }],
    },
    { projectId: "proj-storefront", placeCount: 2, waitingCount: 0, everUsed: true, busy: [], placesBytes: 912 * MB, repositoryBytes: 240 * MB },
    unused("proj-catalog", 88 * MB),
    ...others,
  ];
}

export function fixtureHealthPort(kind: FixtureHealth, now: () => number): HealthPort {
  return { get: async (span) => ({ ok: true, value: fixtureHealth(kind, span, now()) }) };
}
