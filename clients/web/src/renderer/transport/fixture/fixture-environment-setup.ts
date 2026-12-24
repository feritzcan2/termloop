import type { ProjectRunEnvironmentDetectResult, ProjectRunEnvironmentDto, ProjectRunEnvironmentSetUpDto, ProjectRunEnvironmentToolDto } from "@termloop/contract/current";
import { fixtureSizing } from "./fixture-docker.js";
import type { RunEnvironmentPort, RunEnvironmentResult } from "../../state/run-environment.js";

const TOOLS: ProjectRunEnvironmentToolDto[] = [
  { name: "node", version: "22", foundIn: ".nvmrc" },
  { name: "pnpm", version: "10.14.0", foundIn: "package.json" },
  { name: "rust", version: "1.90", foundIn: "rust-toolchain.toml" },
];

/** What the server finds in each demo repository. */
export function fixtureDetection(projectId: string, environment: ProjectRunEnvironmentDto): ProjectRunEnvironmentDetectResult {
  if (projectId === "proj-infra") return { missing: [{ reason: "versionUnsupported", tool: "node", version: "0.10", foundIn: "package.json" }] };
  if (projectId === "proj-billing") return { missing: [{ reason: "nothingRecognised" }] };
  return {
    proposal: {
      hash: "4f1c9a27".repeat(8), branch: "main", commit: "3f2a9c41d5e6b7a8c9d0e1f2a3b4c5d6e7f8a9b0", tools: TOOLS, notes: ["memoryTight"],
      sizing: fixtureSizing(),
      downloads: [
        { kind: "image", what: "node:22-bookworm", from: "docker.io", sizeMb: 390 }, { kind: "image", what: "ubuntu/squid:7.2-26.04_stable", from: "docker.io", sizeMb: 80 },
        { kind: "tool", what: "pnpm 10.14.0", from: "registry.npmjs.org", sizeMb: 4 }, { kind: "tool", what: "Rust 1.90", from: "static.rust-lang.org", sizeMb: 260 },
        { kind: "dependencies", what: "pnpm", from: "registry.npmjs.org" }, { kind: "dependencies", what: "rust", from: "static.crates.io" },
      ],
      configuration: {
        ...environment, enabled: true, image: "termloop-env/node-rust:4f1c9a", network: "none", memoryMb: 6_144, cpus: 4, workspaceStorage: "disk",
        warmUpCommands: ["pnpm fetch --store-dir /cache/pnpm", "cargo fetch"], warmUpNetwork: "allowList", warmUpAllowedHosts: ["registry.npmjs.org", "index.crates.io", "static.crates.io"], cacheCopy: true,
      },
    },
  };
}

const FIXTURE_SETUP_STEPS = ["image", "cache", "trial"] as const;

const BUILD = { command: "pnpm run build", outcome: "failed", output: "src/ledger.ts(41,7): error TS2322: Type 'string' is not assignable to type 'number'.\nELIFECYCLE Command failed with exit code 2." } as const;

/** The setup a demo Project starts with, or none. */
export function fixtureSetUp(projectId: string, now: number): ProjectRunEnvironmentSetUpDto | undefined {
  const at = { startedAtEpochMs: now - 32 * 60_000, finishedAtEpochMs: now - 24 * 60_000, tools: TOOLS };
  if (projectId === "proj-orders") return { ...at, state: "failed", step: "cache", failure: "cacheFailed", output: "ERR_PNPM_FETCH_404  GET https://registry.npmjs.org/@acme%2Fledger: Not Found - 404" };
  if (projectId === "proj-mobile") return { ...at, state: "interrupted", step: "image" };
  if (projectId === "proj-checkout") return { ...at, state: "succeeded", step: "trial", build: BUILD };
  if (projectId === "proj-ledger") return { state: "running", step: "cache", startedAtEpochMs: now - 6 * 60_000, tools: TOOLS };
  return undefined;
}

/** Setups in memory, one step after the other. `save` is told the environment
    a finished one turns on. */
export function fixtureEnvironmentSetup(options: Readonly<{
  admin: boolean; stepMs: number; environment: (projectId: string) => ProjectRunEnvironmentDto; save: (value: ProjectRunEnvironmentDto) => void;
  settle: <T>(value: RunEnvironmentResult<T>) => Promise<RunEnvironmentResult<T>>;
}>): Readonly<{ port: Pick<RunEnvironmentPort, "detect" | "setUp" | "cancelSetUp">; of: (projectId: string) => ProjectRunEnvironmentSetUpDto | undefined }> {
  const { admin, settle } = options;
  const known = new Map<string, ProjectRunEnvironmentSetUpDto>();
  const refused = { ok: false, message: "This device can only view, so it cannot set up the run environment." } as const;
  const of = (projectId: string): ProjectRunEnvironmentSetUpDto | undefined => {
    const setUp = known.get(projectId);
    // One the demo starts with stays where it is.
    if (!setUp) return fixtureSetUp(projectId, Date.now());
    if (setUp.state !== "running") return setUp;
    const step = FIXTURE_SETUP_STEPS[Math.floor((Date.now() - setUp.startedAtEpochMs) / options.stepMs)];
    if (step) return { ...setUp, step };
    const done: ProjectRunEnvironmentSetUpDto = { ...setUp, state: "succeeded", step: "trial", finishedAtEpochMs: Date.now(), build: BUILD };
    known.set(projectId, done);
    const { proposal } = fixtureDetection(projectId, options.environment(projectId));
    if (proposal) options.save(proposal.configuration);
    return done;
  };
  return {
    of,
    port: {
      detect: (projectId) => settle({ ok: true, value: fixtureDetection(projectId, options.environment(projectId)) }),
      setUp: (projectId, proposalHash) => {
        if (!admin) return settle(refused);
        const { proposal } = fixtureDetection(projectId, options.environment(projectId));
        if (proposal?.hash !== proposalHash) return settle({ ok: true, value: { accepted: false, refusal: "proposalChanged" } });
        known.set(projectId, { state: "running", step: "image", startedAtEpochMs: Date.now(), tools: proposal.tools });
        return settle({ ok: true, value: { accepted: true } });
      },
      cancelSetUp: (projectId) => {
        if (!admin) return settle(refused);
        const setUp = of(projectId);
        if (setUp?.state !== "running") return settle({ ok: true, value: { accepted: false, refusal: "notRunning" } });
        known.set(projectId, { ...setUp, state: "cancelled", finishedAtEpochMs: Date.now() });
        return settle({ ok: true, value: { accepted: true } });
      },
    },
  };
}
