import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { WebSocketServer } from "ws";
import { methodFor, parseArgs } from "../dist/index.js";
import { AgentCommandError, parseAgentArgs, runAgent } from "../dist/agent-auth.js";

const SECRET = "Sup3rSecretCode_9f2c";
const URL_TEXT = "https://claude.example/oauth/authorize?state=abc";
const CLI = fileURLToPath(new URL("../dist/index.js", import.meta.url));

function operation(overrides = {}) {
  return {
    agentId: "claude", accountId: "default", operationId: "op-1", action: "signIn", phase: "starting",
    verificationUrl: null, userCode: null, acceptsCode: false, message: "Preparing…", expiresAtEpochMs: 15 * 60 * 1000,
    ...overrides,
  };
}

function status(overrides = {}) {
  return {
    agentId: "claude", label: "Claude Code", installed: true, version: "2.1.0", authState: "signedOut",
    installSupported: true, busy: false, operation: null, accountId: "default", identity: null, ...overrides,
  };
}

/// Answers each method from a queue (last answer repeats) and records calls.
function fakeClient(answers) {
  const calls = [];
  const queues = Object.fromEntries(Object.entries(answers).map(([method, value]) => [method, Array.isArray(value) ? [...value] : [value]]));
  return {
    calls,
    async call(method, params) {
      calls.push({ method, params });
      const queue = queues[method];
      if (!queue) throw new Error(`unexpected ${method}`);
      const next = queue.length > 1 ? queue.shift() : queue[0];
      if (next instanceof Error) throw next;
      return typeof next === "function" ? next(params) : structuredClone(next);
    },
  };
}

/// A terminal double with a fake clock: each sleep advances time instead of
/// waiting. Ctrl+C is simulated through `controller`.
function fakeIo({ tty = true, hidden, piped, interruptAfterSleeps } = {}) {
  const controller = new AbortController();
  const state = { clock: 0, sleeps: 0, lastPrompt: undefined };
  const io = {
    lines: [], hiddenCount: 0, pipedCount: 0, state, controller,
    stdinIsTty: tty,
    interrupt: controller.signal,
    now: () => state.clock,
    progress: (line) => io.lines.push(line),
    async sleep(ms, signal) {
      if (signal.aborted) throw signal.reason;
      state.sleeps += 1;
      if (interruptAfterSleeps !== undefined && state.sleeps >= interruptAfterSleeps) controller.abort(new Error("SIGINT"));
      // Long waits (the code-entry deadline) only end by abort here.
      if (ms > 60_000) return new Promise((_, reject) => signal.addEventListener("abort", () => reject(signal.reason), { once: true }));
      state.clock += ms;
    },
    async readHiddenLine(prompt, signal) {
      io.hiddenCount += 1;
      state.lastPrompt = prompt;
      return typeof hidden === "function" ? hidden(signal, controller) : hidden ?? "";
    },
    async readPipedLine() {
      io.pipedCount += 1;
      return piped ?? "";
    },
  };
  return io;
}

function claudeFlow(extra = {}) {
  return fakeClient({
    "agent.authStatusList": [[status()]],
    "agent.authStart": operation(),
    "agent.authGet": [
      operation({ phase: "awaitingCode", verificationUrl: URL_TEXT, acceptsCode: true, message: "Open the sign-in page." }),
      operation({ phase: "succeeded", message: "Signed in on this server." }),
    ],
    "agent.authSubmitCode": operation({ phase: "awaitingCode", verificationUrl: URL_TEXT, message: "Checking the authorization code…" }),
    "agent.authCancel": operation({ phase: "cancelled", message: "Setup cancelled." }),
    ...extra,
  });
}

function assertNoSecret(...texts) {
  for (const text of texts) assert.ok(!String(text).includes(SECRET), `secret leaked into: ${String(text).slice(0, 200)}`);
}

test("parses agent commands in the grouped style and maps them to the existing methods", () => {
  const login = parseArgs(["agent", "login", "--agent", "claude"], {});
  assert.equal(login.command, "agent-login");
  assert.deepEqual(login.params, { command: "agent-login", agentId: "claude", accountId: "default", codeFromStdin: false });
  assert.equal(methodFor(login.command), "agent.authStart");
  assert.equal(methodFor(parseArgs(["agent", "status"], {}).command), "agent.authStatusList");
  assert.equal(methodFor(parseArgs(["agent", "install", "--agent", "codex"], {}).command), "agent.install");
  assert.equal(methodFor(parseArgs(["agent", "logout", "--agent", "codex"], {}).command), "agent.authLogout");
  // The pre-existing session launcher keeps its name.
  assert.equal(methodFor(parseArgs(["agent-launch", "--project", "p", "--cwd", "/", "--agent", "claude", "--ticket", "t"], {}).command), "session.launchAgent");
  assert.deepEqual(parseAgentArgs("agent-login", ["--agent", "codex", "--code-stdin"]).codeFromStdin, true);
  assert.throws(() => parseAgentArgs("agent-login", ["--agent", "gemini"]), /claude or codex/);
  assert.throws(() => parseAgentArgs("agent-install", ["--agent", "claude", "--code-stdin"]), /only for agent login/);
  assert.throws(() => parseAgentArgs("agent-login", ["--agent", "claude", "--account", "../x"]), /--account/);
});

test("never accepts the code as an argument and never repeats it", () => {
  for (const argv of [["agent", "login", "--agent", "claude", "--code", SECRET], ["agent", "login", "--agent", "claude", `--code=${SECRET}`]]) {
    assert.throws(() => parseArgs(argv, {}), (error) => {
      assert.match(error.message, /never taken as an argument/);
      assertNoSecret(error.message);
      return true;
    });
  }
});

test("Claude sign-in on a terminal shows the URL, reads the code hidden, and never prints it", async () => {
  const client = claudeFlow();
  const io = fakeIo({ hidden: `  ${SECRET}  ` });
  const output = await runAgent(client, { command: "agent-login", agentId: "claude", accountId: "default", codeFromStdin: false }, io);
  assert.equal(io.hiddenCount, 1);
  assert.equal(io.pipedCount, 0);
  assert.match(io.state.lastPrompt, /not shown/);
  const submitted = client.calls.find((entry) => entry.method === "agent.authSubmitCode");
  assert.deepEqual(submitted.params, { agentId: "claude", accountId: "default", operationId: "op-1", code: SECRET });
  assert.ok(io.lines.some((line) => line.includes(URL_TEXT)));
  assert.equal(output.human, "claude sign-in: Signed in on this server.");
  assertNoSecret(output.human, JSON.stringify(output.json), ...io.lines);
});

test("refuses a piped stdin without --code-stdin before any sign-in starts", async () => {
  const client = claudeFlow();
  const io = fakeIo({ tty: false, piped: SECRET });
  await assert.rejects(runAgent(client, { command: "agent-login", agentId: "claude", accountId: "default", codeFromStdin: false }, io), (error) => {
    assert.ok(error instanceof AgentCommandError);
    assert.match(error.message, /stdin is not a terminal/);
    return true;
  });
  assert.deepEqual(client.calls, []);
  assert.equal(io.pipedCount, 0);
});

test("refuses --code-stdin on a terminal so a typed code is never echoed", async () => {
  const client = claudeFlow();
  await assert.rejects(runAgent(client, { command: "agent-login", agentId: "claude", accountId: "default", codeFromStdin: true }, fakeIo()), /reads the code from a pipe/);
  assert.deepEqual(client.calls, []);
});

test("--code-stdin reads the code from the pipe", async () => {
  const client = claudeFlow();
  const io = fakeIo({ tty: false, piped: SECRET });
  const output = await runAgent(client, { command: "agent-login", agentId: "claude", accountId: "default", codeFromStdin: true }, io);
  assert.equal(io.pipedCount, 1);
  assert.equal(io.hiddenCount, 0);
  assert.equal(client.calls.find((entry) => entry.method === "agent.authSubmitCode").params.code, SECRET);
  assertNoSecret(output.human, JSON.stringify(output.json), ...io.lines);
});

test("a malformed code is refused without being repeated and the attempt is cancelled", async () => {
  const client = claudeFlow();
  const io = fakeIo({ hidden: `${SECRET} extra` });
  await assert.rejects(runAgent(client, { command: "agent-login", agentId: "claude", accountId: "default", codeFromStdin: false }, io), (error) => {
    assert.match(error.message, /not a sign-in code/);
    assertNoSecret(error.message);
    return true;
  });
  assert.ok(client.calls.some((entry) => entry.method === "agent.authCancel"));
  assert.ok(!client.calls.some((entry) => entry.method === "agent.authSubmitCode"));
});

test("a daemon refusal of the code never carries the code and cancels the attempt", async () => {
  const refusal = Object.assign(new Error("This sign-in attempt is not waiting for a code."), { code: "operationFailed" });
  const client = claudeFlow({ "agent.authSubmitCode": refusal });
  const io = fakeIo({ hidden: SECRET });
  await assert.rejects(runAgent(client, { command: "agent-login", agentId: "claude", accountId: "default", codeFromStdin: false }, io), (error) => {
    assertNoSecret(error.message);
    return true;
  });
  assert.ok(client.calls.some((entry) => entry.method === "agent.authCancel"));
});

test("Codex device sign-in shows the verification URL and user code and needs no input", async () => {
  const client = fakeClient({
    "agent.authStatusList": [[status({ agentId: "codex", label: "Codex" })]],
    "agent.authStart": operation({ agentId: "codex" }),
    "agent.authGet": [
      operation({ agentId: "codex", phase: "awaitingBrowser", verificationUrl: "https://auth.openai.com/codex/device", userCode: "ABCD-1234", message: "Enter the code." }),
      operation({ agentId: "codex", phase: "awaitingBrowser", verificationUrl: "https://auth.openai.com/codex/device", userCode: "ABCD-1234", message: "Enter the code." }),
      operation({ agentId: "codex", phase: "succeeded", message: "Signed in on this server." }),
    ],
  });
  const io = fakeIo({ tty: false });
  const output = await runAgent(client, { command: "agent-login", agentId: "codex", accountId: "default", codeFromStdin: false }, io);
  assert.equal(io.hiddenCount + io.pipedCount, 0);
  assert.equal(io.lines.filter((line) => line.includes("https://auth.openai.com/codex/device")).length, 1);
  assert.equal(io.lines.filter((line) => line.includes("ABCD-1234")).length, 1);
  assert.equal(output.json.phase, "succeeded");
});

test("Ctrl+C while waiting cancels through agent.authCancel", async () => {
  const client = fakeClient({
    "agent.authStatusList": [[status({ agentId: "codex", label: "Codex" })]],
    "agent.authStart": operation({ agentId: "codex", phase: "awaitingBrowser", verificationUrl: "https://x.example", userCode: "C-1" }),
    "agent.authGet": [
      operation({ agentId: "codex", phase: "awaitingBrowser", message: "Cancelling…" }),
      operation({ agentId: "codex", phase: "cancelled", message: "Setup cancelled." }),
    ],
    "agent.authCancel": operation({ agentId: "codex", phase: "awaitingBrowser", message: "Cancelling…" }),
  });
  const io = fakeIo({ tty: true, interruptAfterSleeps: 1 });
  await assert.rejects(runAgent(client, { command: "agent-login", agentId: "codex", accountId: "default", codeFromStdin: false }, io), (error) => {
    assert.equal(error.code, "interrupted");
    assert.match(error.message, /Cancelled\. codex sign-in: Setup cancelled\./);
    return true;
  });
  const cancel = client.calls.find((entry) => entry.method === "agent.authCancel");
  assert.deepEqual(cancel.params, { agentId: "codex", accountId: "default", operationId: "op-1" });
});

test("Ctrl+C at the hidden prompt cancels without submitting anything", async () => {
  const client = claudeFlow();
  const io = fakeIo({
    hidden: (signal, controller) => {
      controller.abort(new Error("SIGINT"));
      return Promise.reject(signal.reason ?? new Error("interrupted"));
    },
  });
  await assert.rejects(runAgent(client, { command: "agent-login", agentId: "claude", accountId: "default", codeFromStdin: false }, io), (error) => error.code === "interrupted");
  assert.ok(client.calls.some((entry) => entry.method === "agent.authCancel"));
  assert.ok(!client.calls.some((entry) => entry.method === "agent.authSubmitCode"));
  // Raw mode delivers Ctrl+C as input: the prompt rejects without SIGINT.
  const rawClient = claudeFlow();
  const rawCtrlC = fakeIo({ hidden: () => Promise.reject(Object.assign(new Error("interrupted"), { name: "InterruptedInput" })) });
  await assert.rejects(runAgent(rawClient, { command: "agent-login", agentId: "claude", accountId: "default", codeFromStdin: false }, rawCtrlC), (error) => error.code === "interrupted");
  assert.ok(rawClient.calls.some((entry) => entry.method === "agent.authCancel"));
});

test("polling is bounded: a never-ending attempt is cancelled", async () => {
  const client = fakeClient({
    "agent.authStatusList": [[status({ agentId: "codex", label: "Codex" })]],
    "agent.authStart": operation({ agentId: "codex", expiresAtEpochMs: 60_000 }),
    "agent.authGet": operation({ agentId: "codex", phase: "awaitingBrowser", verificationUrl: "https://x.example", userCode: "C-1", expiresAtEpochMs: 60_000 }),
    "agent.authCancel": operation({ agentId: "codex", phase: "cancelled", message: "Setup cancelled." }),
  });
  const io = fakeIo({ tty: false });
  await assert.rejects(runAgent(client, { command: "agent-login", agentId: "codex", accountId: "default", codeFromStdin: false }, io), /Gave up waiting/);
  assert.ok(io.state.clock <= 60_000 + 30_000 + 1000);
  assert.ok(client.calls.some((entry) => entry.method === "agent.authCancel"));
});

test("install and logout follow the operation; status suggests the next command", async () => {
  const install = fakeClient({
    "agent.authStatusList": [[status({ installed: false })]],
    "agent.install": operation({ action: "install", phase: "installing" }),
    "agent.authGet": operation({ action: "install", phase: "succeeded", message: "Installed. Ready to sign in." }),
  });
  assert.equal((await runAgent(install, { command: "agent-install", agentId: "claude", accountId: "default" }, fakeIo())).human, "claude install: Installed. Ready to sign in.");
  const failed = fakeClient({
    "agent.authLogout": operation({ action: "signOut", phase: "failed", message: "The provider command failed." }),
  });
  await assert.rejects(runAgent(failed, { command: "agent-logout", agentId: "claude", accountId: "default" }, fakeIo()), /claude sign-out: The provider command failed\. \(failed\)/);
  const listed = fakeClient({ "agent.authStatusList": [[status({ installed: false, version: null }), status({ agentId: "codex", label: "Codex\u001b[31m", authState: "signedIn" })]] });
  const output = await runAgent(listed, { command: "agent-status" }, fakeIo());
  assert.equal(output.human, [
    "Claude Code (claude): not installed, signed out. Next: termloopctl agent install --agent claude",
    "Codex[31m (codex): installed 2.1.0, signed in. Plan or subscription: not checked; signed in does not mean the account can run the agent.",
  ].join("\n"));
  const notInstalled = fakeClient({ "agent.authStatusList": [[status({ installed: false })]] });
  await assert.rejects(runAgent(notInstalled, { command: "agent-login", agentId: "claude", accountId: "default", codeFromStdin: false }, fakeIo()), /Next: termloopctl agent install --agent claude/);
  assert.ok(!notInstalled.calls.some((entry) => entry.method === "agent.authStart"));
});

/// A fake daemon on an ephemeral loopback port that answers the agent methods.
async function fakeDaemon(handler) {
  const server = new WebSocketServer({ host: "127.0.0.1", port: 0 });
  const requests = [];
  server.on("connection", (socket) => socket.on("message", (data) => {
    const request = JSON.parse(String(data));
    requests.push(request);
    const result = handler(request.method, request.params);
    socket.send(JSON.stringify(result instanceof Error
      ? { id: request.id, ok: false, error: { code: "operationFailed", message: result.message } }
      : { id: request.id, ok: true, result }));
  }));
  await new Promise((resolve) => server.once("listening", resolve));
  return { url: `ws://127.0.0.1:${server.address().port}/control`, requests, close: () => new Promise((resolve) => server.close(resolve)) };
}

function runCli(args, url, stdin) {
  return new Promise((resolve) => {
    const child = spawn(process.execPath, [CLI, ...args, "--url", url], {
      env: { PATH: process.env.PATH, TERMLOOP_TOKEN: "t".repeat(64) },
      stdio: ["pipe", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => { stdout += chunk; });
    child.stderr.on("data", (chunk) => { stderr += chunk; });
    child.on("close", (code) => resolve({ code, stdout, stderr, argv: child.spawnargs.join(" ") }));
    child.stdin.end(stdin);
  });
}

test("the built CLI reads a piped code only with --code-stdin and never echoes it", async () => {
  let gets = 0;
  const daemon = await fakeDaemon((method, params) => {
    switch (method) {
      case "agent.authStatusList": return [status()];
      case "agent.authStart": return operation();
      case "agent.authGet": return (gets += 1) === 1
        ? operation({ phase: "awaitingCode", verificationUrl: URL_TEXT, acceptsCode: true })
        : operation({ phase: "succeeded", message: "Signed in on this server." });
      case "agent.authSubmitCode": return params.code === SECRET ? operation({ phase: "awaitingCode", message: "Checking…" }) : new Error("wrong code");
      case "agent.authCancel": return operation({ phase: "cancelled", message: "Setup cancelled." });
      default: return new Error(`unexpected ${method}`);
    }
  });
  try {
    const refused = await runCli(["agent", "login", "--agent", "claude"], daemon.url, `${SECRET}\n`);
    assert.equal(refused.code, 2);
    assert.match(refused.stderr, /stdin is not a terminal/);
    assert.ok(!daemon.requests.some((request) => request.method === "agent.authStart"));
    assertNoSecret(refused.stdout, refused.stderr, refused.argv);

    const piped = await runCli(["agent", "login", "--agent", "claude", "--code-stdin"], daemon.url, `${SECRET}\n`);
    assert.equal(piped.code, 0, piped.stderr);
    assert.equal(piped.stdout.trim(), "claude sign-in: Signed in on this server.");
    assert.match(piped.stderr, /claude\.example\/oauth/);
    assert.equal(daemon.requests.find((request) => request.method === "agent.authSubmitCode").params.code, SECRET);
    assertNoSecret(piped.stdout, piped.stderr, piped.argv);

    const argv = await runCli(["agent", "login", "--agent", "claude", "--code", SECRET], daemon.url, "");
    assert.equal(argv.code, 2);
    assert.match(argv.stderr, /never taken as an argument/);
    assertNoSecret(argv.stdout, argv.stderr);
  } finally {
    await daemon.close();
  }
});
