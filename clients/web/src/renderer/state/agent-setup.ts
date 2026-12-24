import type { AgentAuthOperationDto, AgentAuthStatusDto, AgentConnectionProvider } from "@termloop/contract/current";
import { cleanLine } from "../model/untrusted.js";
import type { TeamResult } from "./team.js";

/** Installing an agent program on the server and signing it in, from the
    Runtimes page. The server runs the work and keeps going without this page;
    a flow here only starts it, follows it and passes on a pasted code. */

/** A program and the server account it is set up for. */
export type AgentProgram = Readonly<{ agentId: AgentConnectionProvider; accountId: string }>;

export type AgentSetupAction = "install" | "signIn";

export type AgentSetupRef = AgentProgram & Readonly<{ operationId: string }>;

export interface AgentSetupPort {
  start(program: AgentProgram, action: AgentSetupAction): Promise<TeamResult<AgentAuthOperationDto>>;
  read(ref: AgentSetupRef): Promise<TeamResult<AgentAuthOperationDto>>;
  cancel(ref: AgentSetupRef): Promise<TeamResult<AgentAuthOperationDto>>;
  submitCode(ref: AgentSetupRef, code: string): Promise<TeamResult<AgentAuthOperationDto>>;
}

/** What the server says about setting up one program. */
export type ProgramSetup = Readonly<{
  program: AgentProgram;
  /** What it needs next; null when it is ready or the server cannot do it. */
  action: AgentSetupAction | null;
  /** This device's own work on it that still runs. */
  operation: AgentAuthOperationDto | null;
  /** Why nothing can be started now. */
  blocked: string | null;
}>;

const ELSEWHERE = "A sign-in or install is already running, started in another browser or in a terminal. Check again when it is done.";

function runs(operation: AgentAuthOperationDto): boolean {
  return operation.phase === "starting" || operation.phase === "installing" || operation.phase === "awaitingBrowser" || operation.phase === "awaitingCode";
}

export function programSetup(status: AgentAuthStatusDto): ProgramSetup {
  // The server shows an operation only to the device that started it.
  const { operation } = status;
  const own = operation && operation.action !== "signOut" && runs(operation) ? operation : null;
  return {
    program: { agentId: status.agentId, accountId: status.accountId },
    action: !status.installed ? (status.installSupported ? "install" : null) : status.authState === "signedIn" ? null : "signIn",
    operation: own,
    blocked: !status.busy || own ? null : operation?.phase === "failed" ? cleanLine(operation.message, 400) : ELSEWHERE,
  };
}

/** Why a pasted code cannot be sent, checked as the server checks it. Never
    repeats the code. */
export function codeProblem(code: string): string | null {
  if (!code) return "Paste the code from the sign-in page.";
  return code.length > 2048 || /[\s\u0000-\u001f\u007f-\u009f]/.test(code) ? "That is not a sign-in code. Paste only the code, without spaces." : null;
}

export type AgentSetupState =
  | Readonly<{ kind: "idle" }>
  | Readonly<{ kind: "starting"; action: AgentSetupAction }>
  | Readonly<{ kind: "running"; operation: AgentAuthOperationDto; sending: "code" | "cancel" | null; problem: string | null }>
  | Readonly<{ kind: "ended"; action: AgentSetupAction; outcome: "succeeded" | "failed" | "expired" | "cancelled"; message: string }>;

type Outcome = Extract<AgentSetupState, { kind: "ended" }>["outcome"];

export const SETUP_POLL_MS = 1_000;
/** Reads in a row that may fail before the flow gives up. */
const MISSES_MAX = 3;

export type AgentSetupTimers = Readonly<{ setTimer: (callback: () => void, delayMs: number) => unknown; clearTimer: (handle: unknown) => void }>;

const BROWSER_TIMERS: AgentSetupTimers = {
  setTimer: (callback, delayMs) => setTimeout(callback, delayMs),
  clearTimer: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
};

function endedMessage(outcome: Outcome, action: AgentSetupAction, message: string): string {
  const what = action === "install" ? "install" : "sign-in";
  switch (outcome) {
    case "succeeded": return action === "install" ? "Installed." : "Signed in.";
    case "expired": return `The ${what} ran out of time.`;
    case "cancelled": return `The ${what} was cancelled.`;
    case "failed": return cleanLine(message, 400) || `The ${what} failed.`;
  }
}

/** Follows the setup of one program. It asks the server only between `open`
    and `close`, only while something runs, and never twice at once. */
export class AgentSetupFlow {
  #state: AgentSetupState = { kind: "idle" };
  readonly #listeners = new Set<() => void>();
  #open = false;
  #timer: unknown = null;
  #asking = false;
  #misses = 0;
  /** Counts what the person did, so an older read cannot undo it. */
  #turn = 0;
  #endedId: string | null = null;

  constructor(
    private readonly port: AgentSetupPort,
    private readonly program: AgentProgram,
    private readonly onEnded: () => void,
    private readonly timers: AgentSetupTimers = BROWSER_TIMERS,
  ) {}

  readonly getState = (): AgentSetupState => this.#state;

  readonly subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => { this.#listeners.delete(listener); };
  };

  /** The page is shown and connected. */
  open(): void {
    this.#open = true;
    this.#misses = 0;
    this.#schedule();
  }

  close(): void {
    this.#open = false;
    this.#clearTimer();
  }

  /** Picks up what this device started before: in another tab, or before the
      page was loaded again. */
  adopt(operation: AgentAuthOperationDto | null): void {
    if (!operation || operation.operationId === this.#endedId || this.#state.kind === "starting" || this.#state.kind === "running") return;
    this.#apply(operation);
  }

  async start(action: AgentSetupAction): Promise<void> {
    if (!this.#open || this.#state.kind === "starting" || this.#state.kind === "running") return;
    this.#set({ kind: "starting", action });
    const result = await this.port.start(this.program, action);
    if (result.ok) this.#apply(result.value);
    else this.#end(action, "failed", result.message);
  }

  /** Sends the pasted code and keeps no copy. Answers what is wrong with it
      when it was not sent. */
  submit(pasted: string): string | null {
    const state = this.#state;
    if (state.kind !== "running" || state.sending || !state.operation.acceptsCode) return null;
    const code = pasted.trim();
    const problem = codeProblem(code);
    if (problem) return problem;
    void this.#command("code", (ref) => this.port.submitCode(ref, code).then((result) =>
      result.ok || !result.message.includes(code) ? result : { ok: false, message: "The server did not take the code." }));
    return null;
  }

  async cancel(): Promise<void> {
    if (this.#state.kind === "running" && !this.#state.sending) await this.#command("cancel", (ref) => this.port.cancel(ref));
  }

  async #command(sending: "code" | "cancel", send: (ref: AgentSetupRef) => Promise<TeamResult<AgentAuthOperationDto>>): Promise<void> {
    if (this.#state.kind !== "running") return;
    this.#turn += 1;
    this.#clearTimer();
    const { operation } = this.#state;
    this.#set({ kind: "running", operation, sending, problem: null });
    const result = await send(this.#ref(operation));
    if (result.ok) {
      this.#apply(result.value);
      return;
    }
    this.#set({ kind: "running", operation, sending: null, problem: result.message });
    this.#schedule();
  }

  #ref(operation: AgentAuthOperationDto): AgentSetupRef {
    return { ...this.program, operationId: operation.operationId };
  }

  #apply(operation: AgentAuthOperationDto): void {
    const before = this.#state.kind === "running" ? this.#state : null;
    this.#misses = 0;
    if (runs(operation)) {
      // A cancelled one still runs until the server has stopped it.
      this.#set({ kind: "running", operation, sending: before?.sending === "cancel" ? "cancel" : null, problem: before?.problem ?? null });
      this.#schedule();
      return;
    }
    this.#endedId = operation.operationId;
    this.#end(operation.action === "install" ? "install" : "signIn", operation.phase as Outcome, operation.message);
  }

  #end(action: AgentSetupAction, outcome: Outcome, message: string): void {
    this.#clearTimer();
    this.#set({ kind: "ended", action, outcome, message: endedMessage(outcome, action, message) });
    if (this.#open) this.onEnded();
  }

  #schedule(): void {
    this.#clearTimer();
    if (this.#open && this.#state.kind === "running") this.#timer = this.timers.setTimer(() => { this.#timer = null; void this.#poll(); }, SETUP_POLL_MS);
  }

  async #poll(): Promise<void> {
    if (this.#state.kind !== "running") return;
    if (this.#asking) {
      this.#schedule();
      return;
    }
    const turn = this.#turn;
    const { operation } = this.#state;
    this.#asking = true;
    const result = await this.port.read(this.#ref(operation));
    this.#asking = false;
    if (turn !== this.#turn || this.#state.kind !== "running") return;
    if (result.ok) this.#apply(result.value);
    // A lost connection closes the flow; it goes on when that is back.
    else if (this.#open && ++this.#misses >= MISSES_MAX) this.#end(operation.action === "install" ? "install" : "signIn", "failed", result.message);
    else this.#schedule();
  }

  #clearTimer(): void {
    if (this.#timer !== null) this.timers.clearTimer(this.#timer);
    this.#timer = null;
  }

  #set(state: AgentSetupState): void {
    this.#state = state;
    for (const listener of this.#listeners) listener();
  }
}
