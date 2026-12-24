// @vitest-environment jsdom
import type { AgentAuthOperationDto, AgentAuthStatusDto } from "@termloop/contract/current";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AgentSetupFlow, codeProblem, programSetup, SETUP_POLL_MS, type AgentSetupPort } from "../src/renderer/state/agent-setup.js";
import type { TeamPort, TeamResult } from "../src/renderer/state/team.js";
import { fixtureAgentSetup, type FixturePrograms } from "../src/renderer/transport/fixture/fixture-agent-setup.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { fixtureAgents } from "../src/renderer/transport/fixture/fixture-setup.js";
import { fixtureTeam } from "../src/renderer/transport/fixture/fixture-team.js";
import { SetupProgress } from "../src/renderer/ui/AgentSetup.js";
import { AgentCheckRow } from "../src/renderer/ui/readiness.js";
import { TeamView } from "../src/renderer/ui/Team.js";
import { ManualTimers } from "./fake-access-server.js";

const NOW = Date.UTC(2026, 11, 24, 12, 0);
const CLAUDE = { agentId: "claude", accountId: "default" } as const;
const SECRET = "s3cret-code#state";

function operation(changes: Partial<AgentAuthOperationDto> = {}): AgentAuthOperationDto {
  return { ...CLAUDE, operationId: "op-1", action: "signIn", phase: "starting", verificationUrl: null, userCode: null, acceptsCode: false, message: "Preparing…", expiresAtEpochMs: NOW, ...changes };
}
const WAITING = operation({ phase: "awaitingCode", acceptsCode: true, verificationUrl: "https://claude.example/authorize" });
const CHECKING = { ...WAITING, acceptsCode: false };

function status(changes: Partial<AgentAuthStatusDto> = {}): AgentAuthStatusDto {
  return { ...CLAUDE, label: "Claude", installed: true, version: null, authState: "signedOut", installSupported: true, busy: false, operation: null, ...changes };
}

type Answer = TeamResult<AgentAuthOperationDto>;
const ok = (value: AgentAuthOperationDto): Answer => ({ ok: true, value });

/** A flow whose server answers with what the test sets. */
function flowOf() {
  const timers = new ManualTimers();
  const answers = { start: ok(operation()), read: ok(WAITING) as Answer | Promise<Answer>, submitCode: ok(CHECKING), cancel: ok(operation({ phase: "cancelled" })) };
  const calls: string[] = [];
  const answer = (name: keyof typeof answers) => async () => { calls.push(name); return answers[name]; };
  const port: AgentSetupPort = { start: answer("start"), read: answer("read"), submitCode: answer("submitCode"), cancel: answer("cancel") };
  const ended = vi.fn();
  const flow = new AgentSetupFlow(port, CLAUDE, ended, timers);
  return { flow, timers, answers, calls, ended, reads: () => calls.filter((name) => name === "read").length };
}

describe("what a program needs", () => {
  it("is an install, a sign-in or nothing", () => {
    const action = (changes: Partial<AgentAuthStatusDto>) => programSetup(status(changes)).action;
    expect(action({ installed: false })).toBe("install");
    expect(action({ installed: false, installSupported: false })).toBeNull();
    expect(action({})).toBe("signIn");
    expect(action({ authState: "unknown" })).toBe("signIn");
    expect(action({ authState: "signedIn" })).toBeNull();
  });

  it("picks up this device's own work and says when somebody else's runs", () => {
    expect(programSetup(status({ busy: true, operation: WAITING }))).toMatchObject({ operation: WAITING, blocked: null });
    expect(programSetup(status({ busy: true })).blocked).toContain("already running");
    expect(programSetup(status({ busy: true, operation: operation({ phase: "failed", message: "Restart this server before retrying setup." }) })).blocked).toBe("Restart this server before retrying setup.");
    expect(programSetup(status({ operation: operation({ phase: "succeeded" }) }))).toMatchObject({ operation: null, blocked: null });
  });

  it("refuses what is no code without repeating it", () => {
    expect(codeProblem(SECRET)).toBeNull();
    for (const code of ["", "two words", "a\nb", "x".repeat(2049)]) expect(codeProblem(code)).toBeTruthy();
    expect(codeProblem(`${SECRET} x`)).not.toContain(SECRET);
  });
});

describe("following a setup", () => {
  it("signs in with a code, keeps no copy of it, and stops asking at the end", async () => {
    const { flow, timers, answers, ended, reads } = flowOf();
    flow.open();
    await timers.advance(5_000);
    expect(reads()).toBe(0);
    await flow.start("signIn");
    await timers.advance(SETUP_POLL_MS);
    expect(flow.getState()).toMatchObject({ kind: "running", operation: { acceptsCode: true } });
    answers.read = ok(CHECKING);
    expect(flow.submit(` ${SECRET}\n`)).toBeNull();
    expect(JSON.stringify(flow.getState())).not.toContain(SECRET);
    await timers.advance(SETUP_POLL_MS);
    answers.read = ok(operation({ phase: "succeeded" }));
    await timers.advance(SETUP_POLL_MS);
    expect(flow.getState()).toEqual({ kind: "ended", action: "signIn", outcome: "succeeded", message: "Signed in." });
    expect(ended).toHaveBeenCalledTimes(1);
    expect(timers.pending()).toEqual([]);
  });

  it("goes on after a refused code, without the code in what it says", async () => {
    const { flow, timers, answers } = flowOf();
    answers.start = ok(WAITING);
    answers.submitCode = { ok: false, message: `Bad code ${SECRET}` };
    flow.open();
    await flow.start("signIn");
    flow.submit(SECRET);
    await timers.advance(0);
    expect(flow.getState()).toMatchObject({ kind: "running", sending: null, problem: "The server did not take the code." });
    expect(timers.pending()).toEqual([SETUP_POLL_MS]);
  });

  it("never asks twice at once, and an older answer does not undo a cancel", async () => {
    const { flow, timers, answers, reads } = flowOf();
    answers.start = ok(WAITING);
    flow.open();
    await flow.start("signIn");
    let answer: (value: Answer) => void = () => {};
    answers.read = new Promise<Answer>((resolve) => { answer = resolve; });
    await timers.advance(SETUP_POLL_MS);
    answers.cancel = ok(operation({ message: "Cancelling…" }));
    await flow.cancel();
    await timers.advance(SETUP_POLL_MS * 3);
    expect(reads()).toBe(1);
    answers.read = ok(operation({ phase: "cancelled" }));
    answer(ok(WAITING));
    await timers.advance(0);
    expect(flow.getState()).toMatchObject({ kind: "running", sending: "cancel", operation: { acceptsCode: false } });
    await timers.advance(SETUP_POLL_MS);
    expect(flow.getState()).toMatchObject({ kind: "ended", outcome: "cancelled" });
  });

  it("stops when the page closes and goes on when it opens again", async () => {
    const { flow, timers, answers, reads } = flowOf();
    flow.open();
    await flow.start("install");
    flow.close();
    await timers.advance(10_000);
    expect(reads()).toBe(0);
    answers.read = ok(operation({ action: "install", phase: "expired" }));
    flow.open();
    await timers.advance(SETUP_POLL_MS);
    expect(flow.getState()).toMatchObject({ kind: "ended", outcome: "expired", message: "The install ran out of time." });
  });

  it("gives up after a few reads without an answer, and can start again", async () => {
    const { flow, timers, answers, reads } = flowOf();
    flow.open();
    await flow.start("signIn");
    answers.read = { ok: false, message: "The server did not answer." };
    await timers.advance(10_000);
    expect(reads()).toBe(3);
    expect(flow.getState()).toMatchObject({ kind: "ended", outcome: "failed", message: "The server did not answer." });
    await flow.start("signIn");
    expect(flow.getState().kind).toBe("running");
  });

  it("adopts running work once, and not again after it ended", async () => {
    const { flow, timers, answers } = flowOf();
    flow.open();
    flow.adopt(WAITING);
    answers.read = ok(operation({ phase: "failed", message: "The provider command failed." }));
    await timers.advance(SETUP_POLL_MS);
    flow.adopt(WAITING);
    expect(flow.getState()).toMatchObject({ kind: "ended", message: "The provider command failed." });
  });
});

describe("the Runtimes page", () => {
  let root: Root;
  let host: HTMLElement;

  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    vi.useFakeTimers();
    host = document.body.appendChild(document.createElement("div"));
    root = createRoot(host);
  });
  afterEach(() => {
    act(() => root.unmount());
    host.remove();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  const wait = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
  const button = (name: string) => [...host.querySelectorAll("button")].find((value) => (value.getAttribute("aria-label") ?? value.textContent) === name);
  const press = async (name: string) => { await act(async () => button(name)!.click()); };
  const paste = async (code: string) => {
    host.querySelector("input")!.value = code;
    await act(async () => host.querySelector("form")!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })));
  };

  function render(port: TeamPort, admin: boolean, connected = true) {
    act(() => root.render(createElement(TeamView, { route: { view: "teamRuntimes" }, snapshot: demoSnapshot(NOW), identity: { kind: "unreported" }, access: { port, admin, connected }, runs: { port: null, connected }, projectId: null, now: NOW })));
  }
  async function open(programs: FixturePrograms, admin = true): Promise<TeamPort> {
    const now = () => NOW;
    const port = fixtureTeam({ admin, now, agentSetup: fixtureAgentSetup({ admin, now, programs }) });
    render(port, admin);
    await wait(250);
    return port;
  }

  it("signs Claude in with a pasted code that stays nowhere", async () => {
    const stored = vi.spyOn(Storage.prototype, "setItem");
    await open("new");
    await press("Sign in Claude Code");
    await wait(1_500);
    const link = host.querySelector<HTMLAnchorElement>(".agent-setup a")!;
    expect([link.href, link.target, link.rel]).toEqual(["https://claude.example/oauth/authorize?state=fixture", "_blank", "noopener noreferrer"]);
    const field = host.querySelector("input")!;
    expect(document.activeElement).toBe(field);
    await paste("two words");
    expect(host.textContent).toContain("That is not a sign-in code");
    await paste(SECRET);
    expect(field.value).toBe("");
    expect(host.innerHTML).not.toContain(SECRET);
    await wait(3_000);
    expect(host.querySelector(".agent-setup [role=status]")!.textContent).toBe("Signed in.");
    expect(host.textContent).toContain("Installed and signed in.");
    expect(button("Sign in Claude Code")).toBeUndefined();
    expect(host.innerHTML).not.toContain("claude.example");
    expect(window.location.href).not.toContain(SECRET);
    expect(stored).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
    stored.mockRestore();
  });

  it("installs Codex, then shows the code to type on its page", async () => {
    await open("ready");
    expect(host.textContent).not.toContain("termloopctl");
    await press("Install Codex");
    await wait(5_000);
    expect(host.textContent).toContain("Installed.");
    await press("Sign in Codex");
    await wait(1_500);
    expect(host.textContent).toContain("WXYZ-1234");
    expect(host.querySelector("input")).toBeNull();
    await wait(10_000);
    expect(host.textContent).toContain("Signed in.");
  });

  it("offers another try after a refused code, and none after a cancel", async () => {
    await open("new");
    await press("Sign in Claude Code");
    await wait(1_500);
    await paste("wrong");
    await wait(500);
    expect(host.querySelector("[role=alert]")!.textContent).toContain("did not confirm");
    await press("Try again: sign in Claude Code");
    await wait(1_500);
    await press("Cancel setting up Claude Code");
    await wait(500);
    expect(host.textContent).toContain("The sign-in was cancelled.");
    expect(button("Sign in Claude Code")).toBeDefined();
  });

  it("picks up a sign-in this device started, and asks nothing once left or disconnected", async () => {
    const port = await open("running");
    const read = vi.spyOn(port.agentSetup, "read");
    expect(host.querySelector("input")).not.toBeNull();
    // Nobody pressed anything here, so the focus stays where it was.
    expect(document.activeElement).toBe(document.body);
    await wait(1_300);
    expect(read).toHaveBeenCalledTimes(1);
    render(port, true, false);
    await wait(10_000);
    expect(read).toHaveBeenCalledTimes(1);
    render(port, true);
    await wait(1_300);
    expect(read).toHaveBeenCalledTimes(2);
    act(() => root.render(null));
    await wait(10_000);
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("says when somebody else is setting a program up", async () => {
    await open("elsewhere");
    expect(host.textContent).toContain("A sign-in or install is already running");
    expect(button("Sign in Claude Code")).toBeUndefined();
  });

  it("shows a viewer the state and the command, and nothing to press", async () => {
    await open("new", false);
    expect([...host.querySelectorAll(".page-body button")]).toEqual([]);
    expect(host.textContent).toContain("termloopctl agent install --agent codex");
  });
});

describe("the sign-in page's address", () => {
  it("becomes a link only when it is plain https", () => {
    const show = (verificationUrl: string | null) => renderToStaticMarkup(createElement(SetupProgress, {
      label: "Claude", state: { kind: "running", operation: { ...WAITING, verificationUrl }, sending: null, problem: null }, blocked: null, connected: true, field: { current: null }, onSubmit: () => null, onCancel: () => {},
    }));
    expect(show("https://claude.example/a")).toContain('<a href="https://claude.example/a" target="_blank" rel="noopener noreferrer">');
    for (const url of [null, "http://claude.example/", "javascript:alert(1)", "https://claude.example@evil.example/"]) {
      expect(show(url)).not.toContain("<a ");
      expect(show(url)).toContain("no sign-in page that is safe to open");
    }
  });
});

describe("where else a program is not ready", () => {
  const row = (agentId: string, statuses: readonly AgentAuthStatusDto[] | null) => renderToStaticMarkup(createElement(AgentCheckRow, { agent: fixtureAgents(statuses).find((agent) => agent.agentId === agentId)! }));

  it("leads an admin to the Runtimes page and leaves others the command", () => {
    const signedOut = row("claude", [status()]);
    expect(signedOut).toContain('Sign it in on the <a href="#/runtimes">Runtimes page</a>');
    expect(signedOut).not.toContain("termloopctl");
    expect(row("codex", null)).toContain("termloopctl agent install --agent codex");
    expect(row("claude", [status({ installed: false, installSupported: false })])).toContain("Install Node.js with npm");
  });
});
