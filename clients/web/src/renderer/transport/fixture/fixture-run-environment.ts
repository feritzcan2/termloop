import type { ContainerRuntimeDto, ContainerRuntimeState, ProjectAgentDockerDto, ProjectEnvironmentAttemptDto, ProjectEnvironmentAutomationDto, ProjectRunEnvironmentDto, ProjectRunEnvironmentSetUpDto } from "@termloop/contract/current";
import type { RunEnvironmentPort, RunEnvironmentResult, RunEnvironmentStatus } from "../../state/run-environment.js";

const ON = ["proj-payments", "proj-checkout", "proj-billing", "proj-infra", "proj-search", "proj-notify"];

export function fixtureEnvironment(projectId: string): ProjectRunEnvironmentDto {
  const enabled = ON.includes(projectId);
  return {
    projectId, enabled, image: enabled ? "termloop-env/node:4f1c9a" : "", network: "none", memoryMb: 4_096, cpus: 2,
    commandTimeoutSeconds: 600, totalSeconds: 1_800, setupCommands: enabled ? ["npm ci --offline"] : [],
    protectedPaths: [".github/**", "**/CLAUDE.md"], fixerAttemptsMax: 2, workspaceStorage: enabled ? "disk" : "memory", diskMb: 20_480,
  };
}

export const FIXTURE_RUNTIME: ContainerRuntimeDto = { program: "docker", state: "available", allowList: { proxyImage: "ubuntu/squid:7.2-26.04_stable", state: "available" } };

type Prepared = Pick<RunEnvironmentStatus, "automation" | "setUp" | "cache">;

const automation = (state: ProjectEnvironmentAutomationDto["state"], explanation: string, more: Partial<ProjectEnvironmentAutomationDto> = {}): Prepared => ({ automation: { state, explanation, attempts: [], canRetry: state !== "manual" && state !== "off", ...more } });

const NO_AGENT: ProjectEnvironmentAttemptDto = { source: "agent", failure: "agentUnavailable" };
const READY = automation("ready", "Agents build and test this Project on the server.", { level: "recipe" });

function settingUp(step: ProjectRunEnvironmentSetUpDto["step"], startedAtEpochMs: number, source: ProjectRunEnvironmentSetUpDto["source"] = "recipe", attempts: ProjectEnvironmentAttemptDto[] = [], agentRunId?: string): Prepared {
  return { ...automation("settingUp", "The server is preparing the environment.", { canRetry: false, attempts }), setUp: { state: "running", step, startedAtEpochMs, tools: step === "agent" ? [] : [{ name: "node", version: "22" }, { name: "pnpm", version: "10" }], ...(source ? { source } : {}), ...(agentRunId ? { agentRunId } : {}) } };
}

/** How far the server is with each demo Project: every state there is. */
export function fixturePrepared(projectId: string, now: number): Prepared {
  switch (projectId) {
    case "proj-storefront": return automation("queued", "The server prepares the environment as soon as it is this Project's turn.");
    case "proj-ledger": return settingUp("cache", now - 6 * 60_000);
    case "proj-mobile": return settingUp("agent", now - 9 * 60_000, "agent", [{ source: "recipe", failure: "notRecognised", detail: "Java 25 (build.gradle.kts)" }], "setup-mobile");
    case "proj-catalog": return automation("waiting", "The server cannot read the repository right now.", { waitingFor: "repository" });
    case "proj-checkout": return automation("general", "Agents can change code here but not build or test it, because the Project's own build did not work there.", {
      level: "general",
      attempts: [{ source: "recipe", step: "trial", failure: "buildFailed", output: "src/ledger.ts(41,7): error TS2322: Type 'string' is not assignable to type 'number'.\nELIFECYCLE Command failed with exit code 2." }, { source: "agent", failure: "agentGaveUp", agentRunId: "setup-checkout" }],
    });
    case "proj-infra": return automation("general", "Agents can change code here but not build or test it, because its packages need a password.", {
      level: "general", waitingFor: "registryPassword", registry: { host: "pkgs.acme.example", kind: "nuget", reason: "missing" },
      attempts: [{ source: "recipe", step: "cache", failure: "registryPasswordNeeded", detail: "pkgs.acme.example" }, NO_AGENT],
    });
    case "proj-orders": return automation("failed", "The server could not prepare an environment, because the tools could not be installed.", {
      attempts: [
        { source: "recipe", step: "cache", failure: "cacheFailed", output: "ERR_PNPM_FETCH_404  GET https://registry.npmjs.org/@acme%2Fledger: Not Found - 404" }, NO_AGENT,
        { source: "general", step: "image", failure: "imageFailed", output: "E: Failed to fetch http://deb.debian.org/debian/pool/main/g/git/git_2.39.5_amd64.deb" },
      ],
    });
    case "proj-notify": return automation("ready", "Agents build and test here with the packages from before. New ones cannot be downloaded.", {
      level: "recipe", canRetry: false, waitingFor: "registryPassword", registry: { host: "pkgs.dev.azure.com", kind: "nuget", reason: "rejected" },
    });
    case "proj-billing": return automation("nothingToBuild", "The repository has only documents, so there is nothing to build or test.", { level: "nothingToBuild" });
    case "proj-search": return automation("manual", "A person set this environment up, so the server leaves it as it is.", { canTakeOver: true });
    case "proj-mailer": return automation("off", "An admin turned the environment off.", { canTakeOver: true });
    case "proj-payments": return { ...automation("ready", "Agents build and test this Project on the server.", { level: "agent" }), setUp: { state: "succeeded", step: "trial", startedAtEpochMs: now - 6 * 24 * 60 * 60_000, tools: [], agentRunId: "setup-payments" }, cache: { branches: ["main"], current: { branch: "main", commit: "4f1c2ab", warmedAtEpochMs: now - 26 * 60 * 60_000, sizeMb: 1_240 }, keptBuild: { branch: "main", commit: "4f1c2ab", builtAtEpochMs: now - 3 * 60 * 60_000, sizeMb: 1_434 } } };
    default: return READY;
  }
}

/** Whether each demo Project's jobs get a Docker: every state there is. */
export function fixtureAgentDocker(projectId: string): ProjectAgentDockerDto {
  switch (projectId) {
    case "proj-payments": return { on: true, decidedBy: "server", need: { kind: "testcontainers", file: "package.json" }, explanation: "The repository has tests that use Testcontainers (package.json). The server turned it on, because the setup worked with it. An admin can turn it off." };
    case "proj-checkout": return { on: false, asks: true, need: { kind: "compose", file: "compose.yaml" }, explanation: "The repository has a Compose file (compose.yaml). The repository is public, or GitHub does not say, so an admin decides." };
    default: return { on: false, explanation: "Nothing in the repository seems to need it." };
  }
}

/** Only an admin is sent what a command printed. */
function shownTo(admin: boolean, prepared: Prepared): Prepared {
  if (admin || !prepared.automation) return prepared;
  return { ...prepared, automation: { ...prepared.automation, attempts: prepared.automation.attempts.map(({ output: _output, ...attempt }) => attempt) } };
}

const STEPS = ["image", "cache", "trial"] as const;

/** Run environments in memory, on a server whose container engine answers
    unless `state` says otherwise. One that is prepared anew, or whose Project
    was just added, is ready some steps later; so is one whose registry was
    given its password at `givenAt`. */
export function fixtureRunEnvironment(admin: boolean, stepMs = 5_000, state: ContainerRuntimeState = "available", givenAt?: (host: string) => number | undefined): RunEnvironmentPort {
  const saved = new Map<string, ProjectRunEnvironmentDto>();
  const begun = new Map<string, number>();
  const dockers = new Map<string, ProjectAgentDockerDto>();
  const agentDocker = (projectId: string) => dockers.get(projectId) ?? fixtureAgentDocker(projectId);
  const settle = <T>(value: RunEnvironmentResult<T>) => new Promise<RunEnvironmentResult<T>>((resolve) => setTimeout(() => resolve(value), 200));
  const environment = (projectId: string) => saved.get(projectId) ?? fixtureEnvironment(projectId);
  const refused = { ok: false, message: "This device can only view, so it cannot change settings." } as const;
  const prepared = (projectId: string): Prepared => {
    const now = Date.now();
    if (projectId.startsWith("fixture-added-") && !begun.has(projectId)) begun.set(projectId, now);
    const known = fixturePrepared(projectId, now);
    const registry = known.automation?.registry;
    const since = begun.get(projectId) ?? (registry && givenAt?.(registry.host));
    if (since === undefined) return known;
    const step = STEPS[Math.floor((now - since) / stepMs)];
    if (step) return settingUp(step, since);
    saved.set(projectId, { ...environment(projectId), enabled: true, image: "termloop-env/node:4f1c9a" });
    return READY;
  };
  return {
    read: (projectId) => {
      const now = shownTo(admin, prepared(projectId));
      return settle({ ok: true, value: { configuration: environment(projectId), runtime: state === "available" ? FIXTURE_RUNTIME : { program: "docker", state }, agentDocker: agentDocker(projectId), ...now } });
    },
    retry: (projectId, takeOver) => {
      if (!admin) return settle(refused);
      const { automation: now } = prepared(projectId);
      if (!now?.canRetry && !(takeOver && now?.canTakeOver)) return settle({ ok: true, value: { accepted: false, refusal: now?.state === "settingUp" ? "alreadyRunning" : "notManaged" } });
      begun.set(projectId, Date.now());
      return settle({ ok: true, value: { accepted: true } });
    },
    setAgentDocker: (projectId, on) => {
      if (!admin) return settle(refused);
      const { need } = agentDocker(projectId);
      const value: ProjectAgentDockerDto = { on, decidedBy: "person", ...(need ? { need } : {}), explanation: on ? "An admin turned it on." : "An admin turned it off, and it stays off." };
      dockers.set(projectId, value);
      return settle({ ok: true, value });
    },
    saveRules: (projectId, _base, next) => {
      if (!admin) return settle(refused);
      const value = { ...environment(projectId), ...next };
      saved.set(projectId, value);
      return settle({ ok: true, value });
    },
  };
}
