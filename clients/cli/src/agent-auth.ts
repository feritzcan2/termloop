import type {
  AgentAuthOperationDto,
  AgentAuthStatusDto,
  AgentConnectionProvider,
  Method,
} from "@termloop/contract/current";
import { plain, type ControlCaller } from "./teams.js";

/// Install, sign in, and sign out the daemon user's agent CLIs from a shell,
/// through the same daemon operations the desktop's Agent Connections use.
export type AgentCommand = "agent-status" | "agent-install" | "agent-login" | "agent-logout";

export const AGENT_COMMANDS: AgentCommand[] = ["agent-status", "agent-install", "agent-login", "agent-logout"];

export function isAgentCommand(value: string): value is AgentCommand {
  return (AGENT_COMMANDS as string[]).includes(value);
}

export type AgentParams =
  | { command: "agent-status"; agentId?: AgentConnectionProvider; accountId?: string }
  | { command: "agent-install" | "agent-logout"; agentId: AgentConnectionProvider; accountId: string }
  | { command: "agent-login"; agentId: AgentConnectionProvider; accountId: string; codeFromStdin: boolean };

export const AGENT_METHODS: Record<AgentCommand, Method> = {
  "agent-status": "agent.authStatusList",
  "agent-install": "agent.install",
  "agent-login": "agent.authStart",
  "agent-logout": "agent.authLogout",
};

const PROVIDERS: AgentConnectionProvider[] = ["claude", "codex"];
const ACCOUNT_ID = /^(default|[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12})$/;
/// The daemon's own setup attempts expire after 15 minutes; the CLI never
/// follows one longer than this, whatever the daemon reports.
const FOLLOW_LIMIT_MS = 16 * 60 * 1000;
const POLL_INTERVAL_MS = 1000;
const CANCEL_SETTLE_MS = 10_000;
const CODE_MAX_LENGTH = 2048;

export function parseAgentArgs(command: AgentCommand, argv: string[]): AgentParams {
  // A secret given as an argument lands in shell history and the process
  // table; refuse it without repeating it.
  if (argv.some((arg) => arg === "--code" || arg.startsWith("--code="))) {
    throw new Error("the sign-in code is never taken as an argument; paste it when prompted, or pipe it with --code-stdin");
  }
  const option = (name: string) => {
    const index = argv.indexOf(name);
    return index >= 0 ? argv[index + 1] : undefined;
  };
  const agent = (required: boolean) => {
    const raw = option("--agent");
    if (raw === undefined) {
      if (required) throw new Error("missing --agent <claude|codex>");
      return undefined;
    }
    if (!PROVIDERS.includes(raw as AgentConnectionProvider)) throw new Error("--agent must be claude or codex");
    return raw as AgentConnectionProvider;
  };
  const account = () => {
    const raw = option("--account") ?? "default";
    if (!ACCOUNT_ID.test(raw)) throw new Error("--account must be default or an account id");
    return raw;
  };
  if (command !== "agent-login" && argv.includes("--code-stdin")) throw new Error("--code-stdin is valid only for agent login");
  switch (command) {
    case "agent-status": {
      const agentId = agent(false);
      const accountId = option("--account") === undefined ? undefined : account();
      return { command, ...(agentId ? { agentId } : {}), ...(accountId ? { accountId } : {}) };
    }
    case "agent-install":
    case "agent-logout":
      return { command, agentId: agent(true)!, accountId: account() };
    case "agent-login":
      return { command, agentId: agent(true)!, accountId: account(), codeFromStdin: argv.includes("--code-stdin") };
  }
}

/// Everything the agent commands need from the terminal and the clock, so a
/// test can drive them without a TTY or real time.
export type AgentIo = {
  stdinIsTty: boolean;
  /// Prompts on the terminal and reads one line with echo off.
  readHiddenLine(prompt: string, signal: AbortSignal): Promise<string>;
  /// Reads the first line of piped stdin.
  readPipedLine(signal: AbortSignal): Promise<string>;
  /// Human progress (the sign-in URL and user code); kept off stdout.
  progress(line: string): void;
  sleep(ms: number, signal: AbortSignal): Promise<void>;
  now(): number;
  /// Aborted by Ctrl+C.
  interrupt: AbortSignal;
};

export type AgentOutput = { json: unknown; human: string };

/// A failure whose message the CLI prints as-is; `code` picks the exit status.
export class AgentCommandError extends Error {
  constructor(message: string, readonly code: "interrupted" | "agentSetupFailed" | "clientError") {
    super(message);
    this.name = "AgentCommandError";
  }
}

export async function runAgent(client: ControlCaller, params: AgentParams, io: AgentIo): Promise<AgentOutput> {
  switch (params.command) {
    case "agent-status": {
      const statuses = await client.call("agent.authStatusList", {
        ...(params.agentId ? { agentId: params.agentId } : {}),
        ...(params.accountId ? { accountId: params.accountId } : {}),
      });
      return { json: statuses, human: statuses.length === 0 ? "No agent accounts." : statuses.map(statusLine).join("\n") };
    }
    case "agent-install": {
      const status = await accountStatus(client, params.agentId, params.accountId);
      if (status && !status.installSupported) {
        throw new AgentCommandError(`this daemon cannot install ${plain(params.agentId)} itself; install its CLI on the daemon's PATH by hand`, "clientError");
      }
      const operation = await client.call("agent.install", { agentId: params.agentId, accountId: params.accountId });
      return finished(await follow(client, io, operation, undefined));
    }
    case "agent-logout": {
      const operation = await client.call("agent.authLogout", { agentId: params.agentId, accountId: params.accountId });
      return finished(await follow(client, io, operation, undefined));
    }
    case "agent-login": {
      // Decide where a code would come from before anything starts, so a
      // refused invocation leaves no sign-in attempt behind.
      if (params.codeFromStdin && io.stdinIsTty) {
        throw new AgentCommandError("--code-stdin reads the code from a pipe; on a terminal, leave it out and paste the code when prompted", "clientError");
      }
      const codeSource: CodeSource | undefined = io.stdinIsTty ? "terminal" : params.codeFromStdin ? "pipe" : undefined;
      if (!codeSource && params.agentId === "claude") {
        throw new AgentCommandError("Claude sign-in needs the code from its sign-in page, and stdin is not a terminal. Run this in an interactive terminal, or pipe the code with --code-stdin", "clientError");
      }
      const status = await accountStatus(client, params.agentId, params.accountId);
      if (status && !status.installed) {
        throw new AgentCommandError(`${plain(status.label)} is not installed for the daemon's user. Next: termloopctl agent install --agent ${params.agentId}`, "clientError");
      }
      const operation = await client.call("agent.authStart", { agentId: params.agentId, accountId: params.accountId });
      return finished(await follow(client, io, operation, codeSource));
    }
  }
}

type CodeSource = "terminal" | "pipe";

async function accountStatus(client: ControlCaller, agentId: AgentConnectionProvider, accountId: string): Promise<AgentAuthStatusDto | undefined> {
  const statuses = await client.call("agent.authStatusList", { agentId, accountId });
  return statuses.find((entry) => entry.agentId === agentId && entry.accountId === accountId);
}

function active(operation: AgentAuthOperationDto): boolean {
  return operation.phase === "starting" || operation.phase === "installing" || operation.phase === "awaitingBrowser" || operation.phase === "awaitingCode";
}

function finished(operation: AgentAuthOperationDto): AgentOutput {
  const human = `${plain(operation.agentId)} ${actionText(operation.action)}: ${plain(operation.message)}`;
  if (operation.phase !== "succeeded") {
    throw new AgentCommandError(`${human} (${plain(operation.phase)})`, "agentSetupFailed");
  }
  return { json: operation, human };
}

function actionText(action: AgentAuthOperationDto["action"]): string {
  return action === "install" ? "install" : action === "signIn" ? "sign-in" : "sign-out";
}

/// Follows one daemon setup operation to its end: shows the sign-in URL and
/// user code once each, asks for a code when the daemon waits for one, and
/// cancels through the daemon on Ctrl+C or when the bound is reached.
async function follow(client: ControlCaller, io: AgentIo, first: AgentAuthOperationDto, codeSource: CodeSource | undefined): Promise<AgentAuthOperationDto> {
  const ids = { agentId: first.agentId, accountId: first.accountId, operationId: first.operationId };
  const deadline = Math.min(io.now() + FOLLOW_LIMIT_MS, Math.max(first.expiresAtEpochMs, io.now()) + 30_000);
  const stop = new AbortController();
  const onInterrupt = () => stop.abort(new AgentCommandError("interrupted", "interrupted"));
  io.interrupt.addEventListener("abort", onInterrupt, { once: true });
  if (io.interrupt.aborted) onInterrupt();
  let operation = first;
  let shownUrl: string | null = null;
  let shownCode: string | null = null;
  let codeSubmitted = false;
  let lastMessage = "";
  try {
    while (active(operation)) {
      if (stop.signal.aborted) return await cancel(client, io, ids, "Cancelled.", "interrupted");
      if (io.now() >= deadline) return await cancel(client, io, ids, "Gave up waiting for the daemon.", "agentSetupFailed");
      if (operation.message && operation.message !== lastMessage) {
        lastMessage = operation.message;
        io.progress(plain(operation.message));
      }
      if (operation.verificationUrl && operation.verificationUrl !== shownUrl) {
        shownUrl = operation.verificationUrl;
        io.progress(`Open this page in a browser on any device: ${plain(shownUrl)}`);
      }
      if (operation.userCode && operation.userCode !== shownCode) {
        shownCode = operation.userCode;
        io.progress(`Enter this code there: ${plain(shownCode)}`);
      }
      if (operation.acceptsCode && !codeSubmitted) {
        if (!codeSource) {
          return await cancel(client, io, ids, "This sign-in needs a code from its sign-in page, and stdin is not a terminal; run this in an interactive terminal, or pipe the code with --code-stdin.", "clientError");
        }
        const code = await readCode(io, codeSource, stop.signal, deadline).catch(async (error: unknown) => {
          if (stop.signal.aborted) return undefined;
          // Raw mode turns Ctrl+C at the prompt into input, not SIGINT.
          if (error instanceof Error && error.name === "InterruptedInput") return cancel(client, io, ids, "Cancelled.", "interrupted");
          const why = error instanceof Error ? `${error.message.replace(/^./, (first) => first.toUpperCase())}.` : "Could not read the code.";
          return cancel(client, io, ids, why, error instanceof AgentCommandError ? error.code : "clientError");
        });
        if (code === undefined) continue;
        codeSubmitted = true;
        operation = await client.call("agent.authSubmitCode", { ...ids, code });
        continue;
      }
      await io.sleep(POLL_INTERVAL_MS, stop.signal).catch(() => undefined);
      if (stop.signal.aborted) continue;
      operation = await client.call("agent.authGet", ids);
    }
    return operation;
  } catch (error) {
    // A daemon refusal mid-flow (for example of the submitted code) must not
    // leave the attempt running; cancellation is best effort.
    if (!(error instanceof AgentCommandError)) await client.call("agent.authCancel", ids).catch(() => undefined);
    throw error;
  } finally {
    io.interrupt.removeEventListener("abort", onInterrupt);
  }
}

async function readCode(io: AgentIo, source: CodeSource, interrupt: AbortSignal, deadline: number): Promise<string> {
  const timeout = new AbortController();
  const onInterrupt = () => timeout.abort(interrupt.reason);
  interrupt.addEventListener("abort", onInterrupt, { once: true });
  const timer = io.sleep(Math.max(0, deadline - io.now()), timeout.signal).then(
    () => timeout.abort(new AgentCommandError("no code was entered before the sign-in attempt expired", "agentSetupFailed")),
    () => undefined,
  );
  try {
    const raw = source === "terminal"
      ? await io.readHiddenLine("Paste the code from the sign-in page (it is not shown): ", timeout.signal)
      : await io.readPipedLine(timeout.signal);
    return validCode(raw);
  } finally {
    interrupt.removeEventListener("abort", onInterrupt);
    if (!timeout.signal.aborted) timeout.abort(new Error("done"));
    await timer;
  }
}

/// Trims the pasted text and checks it the way the daemon will. Errors never
/// repeat the text.
function validCode(raw: string): string {
  const code = raw.trim();
  if (code === "") throw new AgentCommandError("no code was entered", "clientError");
  if (code.length > CODE_MAX_LENGTH || /[\s\u0000-\u001f\u007f]/.test(code)) {
    throw new AgentCommandError("that is not a sign-in code: it must be one line without spaces or control characters", "clientError");
  }
  return code;
}

/// Cancels through the daemon, then waits briefly for the operation to
/// settle so its provider process is reaped before the CLI exits.
async function cancel(client: ControlCaller, io: AgentIo, ids: { agentId: AgentConnectionProvider; accountId: string; operationId: string }, why: string, code: AgentCommandError["code"]): Promise<never> {
  let operation = await client.call("agent.authCancel", ids);
  const settleBy = io.now() + CANCEL_SETTLE_MS;
  const never = new AbortController().signal;
  while (active(operation) && io.now() < settleBy) {
    await io.sleep(POLL_INTERVAL_MS / 4, never);
    operation = await client.call("agent.authGet", ids);
  }
  const state = active(operation) ? "the daemon is still stopping it" : plain(operation.message);
  throw new AgentCommandError(`${why} ${plain(ids.agentId)} ${actionText(operation.action)}: ${state}`, code);
}

function statusLine(status: AgentAuthStatusDto): string {
  const installed = status.installed ? `installed${status.version ? ` ${plain(status.version)}` : ""}` : "not installed";
  const auth = status.authState === "signedIn" ? "signed in" : status.authState === "signedOut" ? "signed out" : "sign-in state unknown";
  const identity = status.identity?.email ? ` as ${plain(status.identity.email)}` : "";
  const busy = status.busy ? `; busy${status.operation ? ` (${actionText(status.operation.action)}: ${plain(status.operation.message)})` : ""}` : "";
  const account = status.accountId === "default" ? "" : `, account ${plain(status.accountId)}`;
  const next = !status.installed
    ? (status.installSupported ? ` Next: termloopctl agent install --agent ${status.agentId}` : " Next: install its CLI on the daemon's PATH")
    : status.authState !== "signedIn" ? ` Next: termloopctl agent login --agent ${status.agentId}` : "";
  // `signed in` is the provider CLI finding credentials, nothing more.
  const usable = status.installed && status.authState === "signedIn" ? " Plan or subscription: not checked; signed in does not mean the account can run the agent." : "";
  return `${plain(status.label)} (${status.agentId}${account}): ${installed}, ${auth}${identity}${busy}.${usable}${next}`;
}
