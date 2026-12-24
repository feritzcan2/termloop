import type { AgentAuthOperationDto, AgentAuthStatusDto, AgentConnectionProvider } from "@termloop/contract/current";
import type { AgentSetupPort } from "../../state/agent-setup.js";
import type { SetupAgent } from "../../state/server-readiness.js";
import type { TeamResult } from "../../state/team.js";
import { fixtureAgents } from "./fixture-setup.js";

/** How the agent programs of the fixture server start, chosen with
    `?programs=`:
    - `ready` (default): Claude is signed in, Codex is not installed.
    - `new`: Claude is installed but signed out, Codex is not installed.
    - `running`: this device already started Claude's sign-in.
    - `elsewhere`: somebody else is setting up Claude. */
export type FixturePrograms = "ready" | "new" | "running" | "elsewhere";

export function parseFixturePrograms(value: string | null): FixturePrograms {
  return value === "new" || value === "running" || value === "elsewhere" ? value : "ready";
}

type Program = { installed: boolean; signedIn: boolean; operation: AgentAuthOperationDto | null; reads: number };

export type FixtureAgentSetup = Readonly<{ agents: () => readonly SetupAgent[]; port: AgentSetupPort }>;

/** Sets agent programs up in memory. Claude takes any code except `wrong`;
    Codex shows a code of its own and is approved after a few reads. */
export function fixtureAgentSetup(options: Readonly<{ admin: boolean; now: () => number; programs?: FixturePrograms | undefined }>): FixtureAgentSetup {
  const start = options.programs ?? "ready";
  const programs: Record<AgentConnectionProvider, Program> = {
    claude: { installed: true, signedIn: start === "ready", operation: null, reads: 0 },
    codex: { installed: false, signedIn: false, operation: null, reads: 0 },
  };
  let next = 1;
  const settle = <T>(value: TeamResult<T>) => new Promise<TeamResult<T>>((resolve) => setTimeout(() => resolve(value), 200));
  const refused = { ok: false, message: "This device can only view." } as const;

  const begin = (agentId: AgentConnectionProvider, action: "install" | "signIn"): AgentAuthOperationDto => {
    const operation: AgentAuthOperationDto = {
      agentId, accountId: "default", operationId: `fixture-setup-${next++}`, action, phase: action === "install" ? "installing" : "starting",
      verificationUrl: null, userCode: null, acceptsCode: false, message: "Preparing…", expiresAtEpochMs: options.now() + 15 * 60_000,
    };
    Object.assign(programs[agentId], { operation, reads: 0 });
    return operation;
  };
  const end = (program: Program, phase: AgentAuthOperationDto["phase"], message: string) => {
    program.operation = { ...program.operation!, phase, message, verificationUrl: null, userCode: null, acceptsCode: false };
  };
  /** What a second of waiting changes. */
  const advance = (program: Program) => {
    const operation = program.operation!;
    program.reads += 1;
    if (operation.phase === "installing" && program.reads >= 3) {
      program.installed = true;
      end(program, "succeeded", "Installed. Ready to sign in.");
    } else if (operation.phase === "starting") {
      program.operation = operation.agentId === "claude"
        ? { ...operation, phase: "awaitingCode", acceptsCode: true, verificationUrl: "https://claude.example/oauth/authorize?state=fixture" }
        : { ...operation, phase: "awaitingBrowser", userCode: "WXYZ-1234", verificationUrl: "https://codex.example/device" };
    } else if ((operation.phase === "awaitingBrowser" && program.reads >= 8) || (operation.phase === "awaitingCode" && !operation.acceptsCode)) {
      program.signedIn = true;
      end(program, "succeeded", "Signed in on this server.");
    }
  };

  if (start === "running") {
    begin("claude", "signIn");
    advance(programs.claude);
  }

  const status = (agentId: AgentConnectionProvider, label: string): AgentAuthStatusDto => {
    const { installed, signedIn, operation } = programs[agentId];
    const busy = (start === "elsewhere" && agentId === "claude") || (operation !== null && ["starting", "installing", "awaitingBrowser", "awaitingCode"].includes(operation.phase));
    return { agentId, label, installed, version: null, authState: !installed || busy ? "unknown" : signedIn ? "signedIn" : "signedOut", installSupported: true, busy, operation, accountId: "default" };
  };
  /** Runs `change` on the operation `ref` names, and answers it. */
  const on = (ref: Readonly<{ agentId: AgentConnectionProvider; operationId: string }>, change: (program: Program) => void) => {
    const program = programs[ref.agentId];
    if (!options.admin) return settle<AgentAuthOperationDto>(refused);
    if (program.operation?.operationId !== ref.operationId) return settle<AgentAuthOperationDto>({ ok: false, message: "This setup attempt is unavailable or belongs to another connection." });
    change(program);
    return settle<AgentAuthOperationDto>({ ok: true, value: program.operation });
  };
  return {
    agents: () => fixtureAgents(options.admin ? [status("claude", "Claude Code"), status("codex", "Codex")] : null),
    port: {
      start: ({ agentId }, action) => settle<AgentAuthOperationDto>(options.admin ? { ok: true, value: begin(agentId, action) } : refused),
      read: (ref) => on(ref, advance),
      cancel: (ref) => on(ref, (program) => end(program, "cancelled", "Setup cancelled.")),
      submitCode: (ref, code) => on(ref, (program) => {
        if (code === "wrong") end(program, "failed", "The provider did not confirm sign-in. Refresh or start a new attempt.");
        else program.operation = { ...program.operation!, acceptsCode: false, message: "Checking the authorization code…" };
      }),
    },
  };
}
