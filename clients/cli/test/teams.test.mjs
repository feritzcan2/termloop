import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { TermLoopControlError } from "@termloop/contract/current";
import { methodFor, parseArgs } from "../dist/index.js";
import { examplePlaybookText, parseTeamsArgs, plain, runTeams, safeJson } from "../dist/teams.js";
import { EXAMPLE_PLAYBOOK, playbookDocumentFrom, playbookProblems } from "../dist/teams-playbook.js";

const PROJECT = "project-1";
const fixture = new URL("./fixtures/pilot-playbook.json", import.meta.url);

/// Answers each control method with a canned value (or a function of the
/// params) and records every request in order.
function fakeClient(responses) {
  const calls = [];
  return {
    calls,
    async call(method, params) {
      calls.push(params === undefined ? { method } : { method, params });
      const response = responses[method];
      if (response === undefined) throw new Error(`unexpected ${method}`);
      if (response instanceof Error) throw response;
      return typeof response === "function" ? response(params) : structuredClone(response);
    },
  };
}

function pullRequestSource(overrides = {}) {
  return {
    id: "src-1", projectId: PROJECT, provider: "githubPullRequests", name: "Pull requests", enabled: true, generation: 3,
    trackedBranches: ["development", "master"], importPolicy: "autoAdd", autoImportActiveTaskLimit: 5, refreshIntervalSeconds: 300,
    runtimeState: "idle", failureReason: null, lastAttemptAtEpochMs: null, lastSuccessfulAtEpochMs: null, retryAfterEpochMs: null,
    candidateCount: 0, truncated: false, createdAtEpochMs: 1, updatedAtEpochMs: 1, publishVerdicts: true,
    verdictPublication: { failureReason: null, failedTaskCount: 0, retryAfterEpochMs: null, lastPublishedAtEpochMs: null },
    ...overrides,
  };
}

const noFile = async () => { throw new Error("no file expected"); };

test("parses Teams commands into their nested names and maps them to control methods", () => {
  const created = parseArgs(["source", "create", "--project", PROJECT, "--branch", "development", "--branch", "master", "--publish-verdicts", "on"], {});
  assert.equal(created.command, "source-create");
  assert.deepEqual(created.params, {
    command: "source-create", projectId: PROJECT, name: "Pull requests", trackedBranches: ["development", "master"],
    importPolicy: "autoAdd", autoImportActiveTaskLimit: 5, refreshIntervalSeconds: 300, publishVerdicts: true, onlyEnabledDevelopers: true,
  });
  assert.equal(methodFor(created.command), "taskSource.pullRequestCreate");
  assert.equal(methodFor(parseArgs(["source", "update", "--source", "s", "--enable"], {}).command), "taskSource.pullRequestUpdate");
  assert.equal(methodFor(parseArgs(["source", "list", "--project", PROJECT], {}).command), "taskSource.list");
  assert.equal(methodFor(parseArgs(["source", "delete", "--source", "s"], {}).command), "taskSource.delete");
  assert.equal(methodFor(parseArgs(["source", "refresh", "--source", "s"], {}).command), "taskSource.refresh");
  assert.equal(methodFor(parseArgs(["playbook", "apply", "--project", PROJECT, "--file", "p.json"], {}).command), "playbook.update");
  assert.equal(methodFor(parseArgs(["playbook", "show", "--project", PROJECT], {}).command), "playbook.get");
  assert.equal(methodFor(parseArgs(["playbook", "runtime", "--project", PROJECT], {}).command), "playbook.runtime");
  assert.equal(methodFor(parseArgs(["evaluator", "show", "--project", PROJECT], {}).command), "project.taskAutomationGet");
  assert.equal(methodFor(parseArgs(["evaluator", "clear", "--project", PROJECT], {}).command), "project.taskAutomationSet");
  const status = parseArgs(["teams", "status", "--project", PROJECT, "--json"], {});
  assert.equal(status.json, true);
  assert.throws(() => methodFor(status.command), /reads several control methods/);
  assert.deepEqual(parseArgs(["playbook", "apply", "--print-example"], {}).params, { command: "playbook-apply", printExample: true });
});

test("refuses malformed Teams arguments before connecting", () => {
  assert.throws(() => parseTeamsArgs("source-create", ["--project", PROJECT]), /at least one --branch/);
  assert.throws(() => parseTeamsArgs("source-create", ["--project", PROJECT, "--branch", "m", "--refresh-interval", "10"]), /from 60 to 86400/);
  assert.throws(() => parseTeamsArgs("source-create", ["--project", PROJECT, "--branch", "m", "--active-task-limit", "51"]), /from 1 to 50/);
  assert.throws(() => parseTeamsArgs("source-create", ["--project", PROJECT, "--branch", "m", "--publish-verdicts", "yes"]), /on or off/);
  assert.throws(() => parseTeamsArgs("source-create", ["--project", PROJECT, "--branch", "m", "--import-policy", "all"]), /autoAdd or review/);
  assert.throws(() => parseTeamsArgs("source-update", ["--source", "s"]), /at least one of/);
  assert.throws(() => parseTeamsArgs("source-update", ["--source", "s", "--enable", "--disable"]), /either --enable or --disable/);
  assert.throws(() => parseTeamsArgs("playbook-apply", ["--project", PROJECT]), /missing --file/);
  assert.throws(() => parseTeamsArgs("evaluator-set", ["--project", PROJECT, "--agent", "claude"]), /missing --model/);
  assert.throws(() => parseTeamsArgs("evaluator-set", ["--project", PROJECT, "--agent", "claude", "--model", "m", "--permission", "root"]), /--permission must be one of/);
  assert.throws(() => parseTeamsArgs("evaluator-set", ["--project", PROJECT, "--agent", "claude", "--model", "m", "--base-ref", "main"]), /remote branch ref/);
  assert.deepEqual(parseTeamsArgs("evaluator-set", ["--project", PROJECT, "--agent", "codex", "--model", "gpt", "--create-worktree", "--base-ref", "refs/remotes/origin/development"]), {
    command: "evaluator-set", projectId: PROJECT, agentId: "codex", model: "gpt", permission: "plan", reasoning: "default", createWorktree: true, baseRef: "refs/remotes/origin/development",
  });
});

test("source create reads the state revision, then creates with it", async () => {
  const client = fakeClient({
    "taskSource.list": { sources: [], pullRequestSources: [], stateRevision: 41, observationSequence: 0 },
    "taskSource.pullRequestCreate": { source: pullRequestSource(), stateRevision: 42 },
  });
  const output = await runTeams(client, parseTeamsArgs("source-create", ["--project", PROJECT, "--branch", "development", "--branch", "master", "--refresh-interval", "120"]), noFile);
  assert.deepEqual(client.calls, [
    { method: "taskSource.list", params: { projectId: PROJECT } },
    { method: "taskSource.pullRequestCreate", params: { projectId: PROJECT, name: "Pull requests", trackedBranches: ["development", "master"], importPolicy: "autoAdd", autoImportActiveTaskLimit: 5, refreshIntervalSeconds: 120, publishVerdicts: false, onlyEnabledDevelopers: true, expectedRevision: 41 } },
  ]);
  assert.match(output.human, /Created pull-request source src-1/);
  assert.match(output.human, /Tracked branches: development, master/);
});

test("source update keeps every unnamed setting and sends the current generation", async () => {
  const client = fakeClient({
    "project.list": [{ id: "other", name: "Other", folder_path: "/o" }, { id: PROJECT, name: "P", folder_path: "/p" }],
    "taskSource.list": (params) => params.projectId === PROJECT
      ? { sources: [], pullRequestSources: [pullRequestSource()], stateRevision: 7, observationSequence: 0 }
      : { sources: [], stateRevision: 7, observationSequence: 0 },
    "taskSource.pullRequestUpdate": (params) => ({ source: pullRequestSource({ enabled: params.enabled, publishVerdicts: params.publishVerdicts }), stateRevision: 8 }),
  });
  await runTeams(client, parseTeamsArgs("source-update", ["--source", "src-1", "--disable", "--publish-verdicts", "off"]), noFile);
  assert.deepEqual(client.calls.at(-1), {
    method: "taskSource.pullRequestUpdate",
    params: { sourceId: "src-1", name: "Pull requests", enabled: false, trackedBranches: ["development", "master"], importPolicy: "autoAdd", autoImportActiveTaskLimit: 5, refreshIntervalSeconds: 300, publishVerdicts: false, expectedGeneration: 3, expectedRevision: 7 },
  });
});

test("source delete and refresh send the found generation; a Jira source is refused", async () => {
  const listed = { sources: [{ id: "jira-1" }], pullRequestSources: [pullRequestSource()], stateRevision: 9, observationSequence: 0 };
  const client = fakeClient({
    "project.list": [{ id: PROJECT, name: "P", folder_path: "/p" }],
    "taskSource.list": listed,
    "taskSource.delete": { sourceId: "src-1", deleted: true, stateRevision: 10 },
    "taskSource.refresh": { sourceId: "src-1", refreshed: false, failureReason: "credentialsInvalid", candidateCount: 0, truncated: false, observationSequence: 1 },
  });
  const deleted = await runTeams(client, parseTeamsArgs("source-delete", ["--source", "src-1"]), noFile);
  assert.deepEqual(client.calls.at(-1), { method: "taskSource.delete", params: { sourceId: "src-1", expectedGeneration: 3, expectedRevision: 9 } });
  assert.match(deleted.human, /Deleted pull-request source src-1/);
  const refreshed = await runTeams(client, parseTeamsArgs("source-refresh", ["--source", "src-1"]), noFile);
  assert.deepEqual(client.calls.at(-1), { method: "taskSource.refresh", params: { sourceId: "src-1", expectedGeneration: 3 } });
  assert.match(refreshed.human, /Refresh failed: GitHub refused the daemon's credentials \(credentialsInvalid\)\. Next: as the OS user the daemon runs as, run gh auth login/);
  await assert.rejects(runTeams(client, parseTeamsArgs("source-delete", ["--source", "jira-1"]), noFile), /Jira source/);
  await assert.rejects(runTeams(client, parseTeamsArgs("source-delete", ["--source", "missing"]), noFile), /no pull-request source missing/);
});

test("source list explains failure and verdict publication in plain lines", async () => {
  const client = fakeClient({
    "taskSource.list": {
      sources: [],
      pullRequestSources: [pullRequestSource({
        runtimeState: "attention", failureReason: "scopeInvalid", lastAttemptAtEpochMs: 0,
        verdictPublication: { failureReason: "permissionDenied", failedTaskCount: 2, retryAfterEpochMs: null, lastPublishedAtEpochMs: 86_400_000 },
      })],
      stateRevision: 1, observationSequence: 0,
    },
  });
  const output = await runTeams(client, parseTeamsArgs("source-list", ["--project", PROJECT]), noFile);
  assert.match(output.human, /enabled, attention/);
  assert.match(output.human, /Last successful refresh: never; last attempt: 1970-01-01T00:00:00\.000Z/);
  assert.match(output.human, /Failure: the Project folder is not a Git checkout whose origin is a GitHub repository \(scopeInvalid\)/);
  assert.match(output.human, /Last published: 1970-01-02T00:00:00\.000Z; last failure: .*permissionDenied\), 2 Tasks affected/);
  const empty = fakeClient({ "taskSource.list": { sources: [], stateRevision: 1, observationSequence: 0 } });
  assert.match((await runTeams(empty, parseTeamsArgs("source-list", ["--project", PROJECT]), noFile)).human, /No pull-request source\. Next: termloopctl source create/);
});

test("the example Playbook is the fixture, passes the local rules, and prints as JSON", async () => {
  assert.deepEqual(JSON.parse(await readFile(fixture, "utf8")), EXAMPLE_PLAYBOOK);
  assert.deepEqual(JSON.parse(examplePlaybookText()), EXAMPLE_PLAYBOOK);
  assert.deepEqual(playbookProblems(EXAMPLE_PLAYBOOK), []);
  const checks = EXAMPLE_PLAYBOOK.milestones.map((milestone) => milestone.deterministicCheck);
  assert.deepEqual(checks, [null, { kind: "changeReachedBranch", baseBranch: "development" }, null, { kind: "changeReachedBranch", baseBranch: "master" }, null]);
  const printed = await runTeams(fakeClient({}), parseTeamsArgs("playbook-apply", ["--print-example"]), noFile);
  assert.deepEqual(JSON.parse(printed.human), EXAMPLE_PLAYBOOK);
});

test("playbook apply sends the file with the current revisions and drops read-only fields", async () => {
  const shown = { playbook: { ...EXAMPLE_PLAYBOOK, projectId: PROJECT, revision: 4, updatedAtEpochMs: 1, milestones: EXAMPLE_PLAYBOOK.milestones.map((milestone) => ({ ...milestone, routineId: "r" })) }, stateRevision: 12 };
  const client = fakeClient({
    "playbook.get": { playbook: { revision: 4 }, stateRevision: 12 },
    "playbook.update": { playbook: { ...shown.playbook, revision: 5 }, stateRevision: 13 },
  });
  const output = await runTeams(client, parseTeamsArgs("playbook-apply", ["--project", PROJECT, "--file", "shown.json"]), async (file) => {
    assert.equal(file, "shown.json");
    return JSON.stringify(shown);
  });
  const sent = client.calls.at(-1);
  assert.equal(sent.method, "playbook.update");
  assert.equal(sent.params.expectedPlaybookRevision, 4);
  assert.equal(sent.params.expectedRevision, 12);
  assert.deepEqual(sent.params.milestones, EXAMPLE_PLAYBOOK.milestones);
  assert.equal("revision" in sent.params, false);
  assert.match(output.human, /Applied Playbook revision 5/);
  assert.match(output.human, /2\. Merged to development \[merged-to-development\], decided by check changeReachedBranch development/);
  assert.match(output.human, /1\. PR review \[pr-review\], decided by evaluator agent/);
});

test("a refused Playbook names the rules the file breaks; other errors pass through", async () => {
  const broken = structuredClone(EXAMPLE_PLAYBOOK);
  broken.milestones[0].gate = "human";
  broken.milestones[1].deterministicCheck.baseBranch = null;
  broken.milestones[2].rewind = { toMilestoneId: "verified-in-production", when: "regressed", maxTimes: 2 };
  const refused = fakeClient({
    "playbook.get": { playbook: null, stateRevision: 1 },
    "playbook.update": new TermLoopControlError("params do not match the method schema", "invalidMessage", undefined),
  });
  await assert.rejects(
    runTeams(refused, parseTeamsArgs("playbook-apply", ["--project", PROJECT, "--file", "p.json"]), async () => JSON.stringify(broken)),
    (error) => {
      assert.equal(error.code, "invalidMessage");
      assert.match(error.message, /the daemon refused the Playbook: params do not match the method schema/);
      assert.match(error.message, /step 1 \(pr-review\): a human gate needs an approver/);
      assert.match(error.message, /step 2 \(merged-to-development\): changeReachedBranch needs a baseBranch/);
      assert.match(error.message, /step 3 \(verified-on-dev\): rewind.toMilestoneId must name an earlier step/);
      return true;
    },
  );
  const conflict = fakeClient({
    "playbook.get": { playbook: null, stateRevision: 1 },
    "playbook.update": new TermLoopControlError("state revision changed", "revisionConflict", undefined),
  });
  await assert.rejects(
    runTeams(conflict, parseTeamsArgs("playbook-apply", ["--project", PROJECT, "--file", "p.json"]), async () => examplePlaybookText()),
    (error) => error.code === "revisionConflict" && !/Problems found/.test(error.message),
  );
  assert.throws(() => playbookDocumentFrom("{"), /not JSON/);
  // A shown Playbook applies again with the Team agent each step names.
  const shown = { ...EXAMPLE_PLAYBOOK, milestones: [{ ...EXAMPLE_PLAYBOOK.milestones[0], routineId: "r", teamAgentId: "pr-reviewer", fixerTeamAgentId: "agent-fixer", keepWatching: true }] };
  const [step] = playbookDocumentFrom(JSON.stringify(shown)).milestones;
  assert.equal(step.teamAgentId, "pr-reviewer");
  assert.equal(step.fixerTeamAgentId, "agent-fixer");
  assert.equal(step.keepWatching, true);
  assert.deepEqual(playbookProblems({ ...shown, milestones: [{ ...step, gate: "human", approver: "Ada" }] }).filter((problem) => /watching/.test(problem)).length, 1);
  assert.equal("routineId" in step, false);
  assert.throws(() => playbookDocumentFrom("{}"), /"milestones" list/);
});

const automation = (overrides = {}) => ({
  configuration: { workflowId: null, projectId: PROJECT, createWorktree: false, worktreePrefix: "termloop", baseRef: null, agentId: null, model: null, permission: null, reasoning: null, kickoffMessage: null, ...overrides },
  stateRevision: 20,
});
const claudeCapability = { agent_id: "claude", label: "Claude", available: true, version: "2.1", integration_level: "full", degraded_reason: null, models: ["sonnet", "opus"], permissions: ["plan"], reasoning: ["default", "high"], observation_supported: true, quick_action_supported: true, tracked_helpers_supported: true, resume_supported: true, native_fork_supported: true };

test("evaluator set refuses to widen Task automation silently, then sets it through taskAutomationSet", async () => {
  const responses = {
    "project.taskAutomationGet": automation({ kickoffMessage: "Go" }),
    "agent.capabilityList": [claudeCapability],
    "project.taskAutomationSet": (params) => ({ configuration: params, stateRevision: 21 }),
    "steward.configurationGet": { configuration: null },
    "agent.authStatusList": [{ agentId: "claude", label: "Claude", installed: true, version: "2.1", authState: "signedOut", installSupported: true, busy: false, operation: null, accountId: "default" }],
  };
  const narrow = parseTeamsArgs("evaluator-set", ["--project", PROJECT, "--agent", "claude", "--model", "sonnet"]);
  await assert.rejects(runTeams(fakeClient(responses), narrow, noFile), /Re-run with --create-worktree/);
  const noBase = parseTeamsArgs("evaluator-set", ["--project", PROJECT, "--agent", "claude", "--model", "sonnet", "--create-worktree"]);
  await assert.rejects(runTeams(fakeClient(responses), noBase, noFile), /--base-ref refs\/remotes\/origin/);
  const unknown = parseTeamsArgs("evaluator-set", ["--project", PROJECT, "--agent", "gemini", "--model", "x", "--create-worktree", "--base-ref", "refs/remotes/origin/main"]);
  await assert.rejects(runTeams(fakeClient(responses), unknown, noFile), /no agent "gemini" on this daemon; known: claude/);

  let stored = automation({ kickoffMessage: "Go" });
  const client = fakeClient({
    ...responses,
    "project.taskAutomationGet": () => structuredClone(stored),
    "project.taskAutomationSet": (params) => {
      const { expectedRevision: _revision, ...configuration } = params;
      stored = { configuration, stateRevision: 21 };
      return stored;
    },
  });
  const output = await runTeams(client, parseTeamsArgs("evaluator-set", ["--project", PROJECT, "--agent", "claude", "--model", "sonnet", "--reasoning", "high", "--create-worktree", "--base-ref", "refs/remotes/origin/development"]), noFile);
  assert.deepEqual(client.calls.find((call) => call.method === "project.taskAutomationSet").params, {
    projectId: PROJECT, workflowId: null, createWorktree: true, worktreePrefix: "termloop", baseRef: "refs/remotes/origin/development",
    agentId: "claude", model: "sonnet", permission: "plan", reasoning: "high", kickoffMessage: "Go", expectedRevision: 20,
  });
  assert.match(output.human, /\[ok\] Evaluator agent: claude, model sonnet, reasoning high, from Project Task automation; runs with permission plan \(evaluator default\)/);
  assert.match(output.human, /\[no\] Evaluator agent sign-in: signed out\. Next: termloopctl agent login --agent claude/);
});

test("evaluator clear removes only the agent selection", async () => {
  const client = fakeClient({
    "project.taskAutomationGet": automation({ createWorktree: true, baseRef: "refs/remotes/origin/main", agentId: "claude", model: "sonnet", permission: "plan", reasoning: "high", kickoffMessage: "Go" }),
    "project.taskAutomationSet": (params) => ({ configuration: params, stateRevision: 21 }),
  });
  await runTeams(client, parseTeamsArgs("evaluator-clear", ["--project", PROJECT]), noFile);
  assert.deepEqual(client.calls.at(-1).params, {
    projectId: PROJECT, workflowId: null, createWorktree: true, worktreePrefix: "termloop", baseRef: "refs/remotes/origin/main",
    agentId: null, model: null, permission: null, reasoning: null, kickoffMessage: null, expectedRevision: 20,
  });
});

function statusResponses(overrides = {}) {
  return {
    "project.list": [{ id: PROJECT, name: "Pilot", folder_path: "/srv/pilot" }],
    "gitHost.projectRepository": { repository_provider: "github", repository_owner: "acme", repository_project: null, repository_name: "pilot", reason: null },
    "integration.statusList": { integrations: [{ provider: "github", target: "github.com", state: "notAuthenticated", account: null, credentialSource: null, capabilities: [], retryAfterEpochMs: null, checkedAtEpochMs: 1 }] },
    "taskSource.list": { sources: [], pullRequestSources: [], stateRevision: 1, observationSequence: 0 },
    "playbook.get": { playbook: null, stateRevision: 1 },
    "playbook.runtime": { processingTaskIds: [], evaluations: [], activePipelineName: "Pipeline", evaluation: null, processingTaskId: null, steps: [], doneTaskIds: [], stateRevision: 1 },
    "access.status": { enabled: false, listening: false, port: null, access_url: null, server_fingerprint: "sha256:x", error: null, browser_access: { web_root: null, allowed_origins: [] } },
    "project.taskAutomationGet": automation(),
    "steward.configurationGet": { configuration: null },
    "agent.capabilityList": [claudeCapability],
    "agent.authStatusList": [],
    ...overrides,
  };
}

test("teams status counts the access token stored for the repository's owner", async () => {
  const token = { owner: "Acme", accountLogin: "ada", kind: "fineGrained", addedAtEpochMs: 1, state: "accepted", repositories: [] };
  const status = async (tokens) => (await runTeams(fakeClient(statusResponses({ "githubApp.status": { state: "notConfigured", projects: [], tokens } })), parseTeamsArgs("teams-status", ["--project", PROJECT]), noFile)).human;
  assert.match(await status([token]), /\[ok\] GitHub access token: stored for Acme, acts as ada/);
  assert.match(await status([{ ...token, state: "expired" }]), /\[no\] GitHub access token: .*it has expired\. Next: replace it on the dashboard's GitHub page/);
  assert.match(await status([{ ...token, owner: "other" }]), /\[no\] GitHub sign-in \(gh\)/);
});

test("teams status on a fresh daemon says no, and what to run next, for every missing piece", async () => {
  const output = await runTeams(fakeClient(statusResponses()), parseTeamsArgs("teams-status", ["--project", PROJECT]), noFile);
  const lines = output.human.split("\n");
  assert.equal(lines[0], "[ok] Project: Pilot at /srv/pilot");
  assert.equal(lines[1], "[ok] GitHub repository: github.com/acme/pilot");
  for (const line of lines.filter((entry) => entry.startsWith("[no]"))) assert.match(line, / Next: /, line);
  assert.match(output.human, /\[no\] GitHub sign-in \(gh\): notAuthenticated\. Next: as the OS user the daemon runs as, run gh auth login .*ignores GH_TOKEN, GITHUB_TOKEN and GH_CONFIG_DIR/);
  assert.match(output.human, /\[no\] Pull-request source: none.*Next: termloopctl source create --project project-1/);
  assert.match(output.human, /\[no\] Evaluator agent: none.*Next: termloopctl evaluator set --project project-1/);
  assert.match(output.human, /\[no\] Playbook: none applied.*Next: termloopctl playbook apply --project project-1/);
  assert.match(output.human, /\[no\] Access plane: disabled.*Next: termloopctl access enable/);
  assert.match(output.human, /\[no\] Dashboard web root: not set.*Next: termloopctl access browser --web-root/);
  assert.match(output.human, /\[no\] Allowed browser origins: none.*Next: termloopctl access browser --allow-origin/);
  assert.equal(output.json.checks.filter((check) => check.ok === false).length, 7);
});

test("teams status says whether the daemon runs Teams, and how to turn it on", async () => {
  const status = async (serverMode) => (await runTeams(fakeClient(statusResponses({ "system.version": { product: "TermLoop", version: "1.0.0", protocolVersion: "x", ...(serverMode ? { serverMode } : {}) } })), parseTeamsArgs("teams-status", ["--project", PROJECT]), noFile)).human;
  assert.match(await status("teams"), /\[ok\] Teams mode: on/);
  assert.match(await status("desktop"), /\[no\] Teams mode: this is a Desktop daemon.* Next: set TERMLOOP_PRODUCT=teams/);
  assert.doesNotMatch(await status(undefined), /Teams mode/);
});

test("teams status names no folder trust for a headless evaluator, keeps the reminder for a wider permission, and says signed in is not usable", async () => {
  const codex = {
    "project.taskAutomationGet": automation({ createWorktree: true, baseRef: "refs/remotes/origin/main", agentId: "codex", model: "gpt-5", permission: "plan", reasoning: "high" }),
    "agent.capabilityList": [{ ...claudeCapability, agent_id: "codex", label: "Codex" }],
    "agent.authStatusList": [{ agentId: "codex", label: "Codex", installed: true, version: "1", authState: "signedIn", installSupported: true, busy: false, operation: null, accountId: "default" }],
  };
  // The default `plan` permission runs `codex exec`, which asks about no trust.
  const headless = await runTeams(fakeClient(statusResponses(codex)), parseTeamsArgs("teams-status", ["--project", PROJECT]), noFile);
  assert.match(headless.human, /\[ok\] Evaluator agent sign-in: signed in\. Plan or subscription: not checked; signed in does not mean the account can run the agent\./);
  assert.ok(!headless.human.includes("Evaluator folder trust"));
  assert.ok(!headless.json.checks.some((check) => check.check === "Evaluator folder trust"));
  // A Steward setting wider than plan keeps the terminal interface, and the reminder.
  const wider = await runTeams(fakeClient(statusResponses({
    ...codex,
    "steward.configurationGet": { configuration: { agentId: "codex", model: "gpt-5", reasoning: "high", enabled: true, playbookEvaluator: { permission: "default", claudeModel: null, codexModel: null } } },
  })), parseTeamsArgs("teams-status", ["--project", PROJECT]), noFile);
  const trust = wider.json.checks.find((check) => check.check === "Evaluator folder trust");
  assert.equal(trust.ok, null);
  assert.match(wider.human, /\[\?\?\] Evaluator folder trust: unknown: the evaluator runs with permission default, so codex starts in its terminal interface, and the daemon cannot tell whether it already trusts \/srv\/pilot for the OS user the daemon runs as\..*blocked\. Next: as the OS user the daemon runs as, run codex once in \/srv\/pilot, choose "Trust and continue".*permission plan, which needs no trust/);
  // No evaluator agent, no trust reminder.
  const none = await runTeams(fakeClient(statusResponses()), parseTeamsArgs("teams-status", ["--project", PROJECT]), noFile);
  assert.ok(!none.human.includes("Evaluator folder trust"));
});

test("teams status reports a failing source, publication failure, and a stuck evaluation; read errors are unknown, not fatal", async () => {
  const responses = statusResponses({
    "taskSource.list": { sources: [], pullRequestSources: [pullRequestSource({ failureReason: "credentialsInvalid", lastSuccessfulAtEpochMs: 0, verdictPublication: { failureReason: "permissionDenied", failedTaskCount: 1, retryAfterEpochMs: null, lastPublishedAtEpochMs: null } })], stateRevision: 1, observationSequence: 0 },
    "playbook.get": { playbook: { revision: 2, activePipelineName: "PR", milestones: [{ id: "a", title: "PR review" }], savedPipelines: [] }, stateRevision: 1 },
    "playbook.runtime": { processingTaskIds: [], evaluations: [{ routineId: "r", taskId: "t1", mode: "starting", sessionId: null, sourceSessionId: null, reason: "noEvaluatorAgent" }], activePipelineName: "PR", evaluation: null, processingTaskId: null, steps: [{ milestoneId: "a", routineId: "r", waitingTaskIds: ["t1"], progress: [], agentReports: [], nextAttemptAtEpochMs: null }], doneTaskIds: [], stateRevision: 1 },
    "gitHost.projectRepository": new TermLoopControlError("record not found", "notFound", undefined),
  });
  const output = await runTeams(fakeClient(responses), parseTeamsArgs("teams-status", ["--project", PROJECT]), noFile);
  assert.match(output.human, /\[\?\?\] GitHub repository: could not read: notFound: record not found/);
  assert.match(output.human, /\[no\] Pull-request source Pull requests \(src-1\): enabled; tracks development, master; last successful refresh 1970-01-01T00:00:00\.000Z; failing: GitHub refused the daemon's credentials \(credentialsInvalid\)\. Next: as the OS user the daemon runs as, run gh auth login/);
  assert.match(output.human, /\[no\] Verdict publication: on; last failure: .*\(permissionDenied\), 1 Task affected/);
  assert.match(output.human, /\[ok\] Playbook: revision 2, "PR": PR review -> done/);
  assert.match(output.human, /\[no\] Playbook runtime: 1 Task walking; 1 cannot be evaluated: .*\(noEvaluatorAgent\)\. Next: termloopctl evaluator set/);
  await assert.rejects(runTeams(fakeClient(statusResponses()), parseTeamsArgs("teams-status", ["--project", "missing"]), noFile), /no Project missing/);
});

test("playbook runtime says where each Task stands and why it waits", async () => {
  const client = fakeClient({
    "playbook.get": { playbook: { revision: 1, activePipelineName: "PR", milestones: [{ id: "a", title: "PR review" }, { id: "b", title: "Merged to development" }], savedPipelines: [] }, stateRevision: 1 },
    "playbook.runtime": {
      processingTaskIds: [], activePipelineName: "PR", evaluation: null, processingTaskId: null, doneTaskIds: ["t3"], stateRevision: 1,
      evaluations: [{ routineId: "r", taskId: "t1", mode: "starting", sessionId: null, sourceSessionId: null, reason: "noEvaluatorAgent" }],
      steps: [
        { milestoneId: "a", routineId: "r", waitingTaskIds: ["t1"], progress: [], agentReports: [], nextAttemptAtEpochMs: null },
        { milestoneId: "b", routineId: "r2", waitingTaskIds: ["t2"], agentReports: [], nextAttemptAtEpochMs: null, progress: [{ taskId: "t2", verdict: "waiting", evaluator: "deterministic", deterministicFallback: null, evidence: "Not merged into development yet.", decidedAtEpochMs: 0, nextAttemptAtEpochMs: 0, waitingOn: { kind: "pullRequest", reference: "#7" } }] },
      ],
    },
    "task.list": { items: [{ id: "t1", title: "Fix login" }, { id: "t2", title: "Add cache" }, { id: "t3", title: "Old" }] },
  });
  const output = await runTeams(client, parseTeamsArgs("playbook-runtime", ["--project", PROJECT]), noFile);
  assert.match(output.human, /Pipeline "PR": 2 Tasks walking, 1 done\./);
  assert.match(output.human, /- Fix login \(t1\): cannot be evaluated: .*\(noEvaluatorAgent\)\. Next: termloopctl evaluator set/);
  assert.match(output.human, /- Add cache \(t2\): waiting by deterministic, waiting on pullRequest #7; next check 1970-01-01T00:00:00\.000Z/);
  assert.match(output.human, /Evidence: Not merged into development yet\./);
  assert.match(output.human, /Done: Old \(t3\)/);
  assert.deepEqual(client.calls.map((call) => call.method).sort(), ["playbook.get", "playbook.runtime", "task.list"]);
});

test("a step whose agent only reads here is told as a fact, and so is its answer", async () => {
  const responses = {
    "playbook.get": { playbook: { revision: 1, activePipelineName: "PR", milestones: [{ id: "a", title: "PR review", deterministicCheck: null, teamAgentId: "pr-reviewer" }, { id: "b", title: "Merged", deterministicCheck: { kind: "pullRequestMerged", baseBranch: "main" } }], savedPipelines: [] }, stateRevision: 1 },
    "playbook.runtime": {
      processingTaskIds: [], activePipelineName: "PR", evaluation: null, processingTaskId: null, doneTaskIds: [], stateRevision: 1, evaluations: [],
      steps: [
        { milestoneId: "a", routineId: "r", readingOnly: true, waitingTaskIds: ["t1"], agentReports: [], nextAttemptAtEpochMs: null, progress: [{ taskId: "t1", verdict: "waiting", evaluator: "routine", deterministicFallback: null, readingOnly: true, evidence: "Reads well.", decidedAtEpochMs: 0, nextAttemptAtEpochMs: 0 }] },
        { milestoneId: "b", routineId: "r2", readingOnly: true, waitingTaskIds: [], agentReports: [], nextAttemptAtEpochMs: null, progress: [] },
      ],
    },
    "task.list": { items: [{ id: "t1", title: "Fix login" }] },
  };
  const runtime = await runTeams(fakeClient(responses), parseTeamsArgs("playbook-runtime", ["--project", PROJECT]), noFile);
  assert.match(runtime.human, /Step 1 PR review: 1 Task\n  Reading only: the Project has no run environment turned on, so the agent only reads and runs no tests or other commands\./);
  assert.match(runtime.human, /Answered by reading only: the Project had no run environment turned on, so no tests or other commands ran\./);
  assert.equal(runtime.human.match(/Reading only:/g).length, 1);
  const status = await runTeams(fakeClient(statusResponses(responses)), parseTeamsArgs("teams-status", ["--project", PROJECT]), noFile);
  assert.match(status.human, /\[ok\] Reading only: PR review: the Project has no run environment turned on, so the agent only reads/);
  assert.match(status.human, /\[ok\] Playbook runtime: 1 Task walking/);
});

test("playbook show and apply carry a step's actions", async () => {
  const [review, merged] = EXAMPLE_PLAYBOOK.milestones;
  const acting = {
    ...EXAMPLE_PLAYBOOK,
    milestones: [
      { ...review, onNoActions: [{ kind: "comment", text: "{{step}} said {{answer}}, @octocat" }] },
      { ...merged, onYesActions: [] },
    ],
  };
  const document = playbookDocumentFrom(JSON.stringify(acting));
  assert.deepEqual(document.milestones[0].onNoActions, acting.milestones[0].onNoActions);
  assert.equal("onYesActions" in document.milestones[0], false);
  assert.deepEqual(document.milestones[1].onYesActions, []);
  assert.deepEqual(playbookProblems(document), []);

  const text = (value) => [{ kind: "comment", text: value }];
  const problems = playbookProblems({ ...acting, milestones: [
    { ...review, onYesActions: text("{{branch}}"), onNoActions: [{ kind: "fix" }] },
    { ...merged, onYesActions: text("é".repeat(1025)), onNoActions: [...text("a"), ...text("b")] },
  ] }).join("\n");
  assert.match(problems, /step 1 .*: onYesActions\.text can only fill in/);
  assert.match(problems, /step 1 .*: onNoActions\.kind must be "comment", "agent" or "pullRequest"; a fix is the step's fixerTeamAgentId/);
  assert.match(problems, /step 2 .*: onYesActions\.text must be 1-2048 bytes/);
  assert.match(problems, /step 2 .*: onNoActions: only one comment/);

  const playbook = { ...acting, projectId: PROJECT, revision: 1, updatedAtEpochMs: 1 };
  const shown = await runTeams(fakeClient({ "playbook.get": { playbook, stateRevision: 1 } }), parseTeamsArgs("playbook-show", ["--project", PROJECT]), noFile);
  const [, first, second] = shown.human.split("\n");
  assert.match(first, /, comments on no$/);
  assert.doesNotMatch(second, /comments/);
});

test("playbook show and apply carry an agent action", async () => {
  const [review] = EXAMPLE_PLAYBOOK.milestones;
  const act = { kind: "agent", name: "Tell Dana", instructions: "Write Dana.", tools: ["mcp__chat__send_message"] };
  const acting = { ...EXAMPLE_PLAYBOOK, milestones: [{ ...review, onYesActions: [{ kind: "comment", text: "Done." }, act] }] };
  assert.deepEqual(playbookProblems(acting), []);
  const problems = playbookProblems({ ...acting, milestones: [{ ...review, onYesActions: [act, act], onNoActions: [{ kind: "agent", name: "", tools: [] }] }] }).join("\n");
  assert.match(problems, /onYesActions: only one agent action per answer/);
  assert.match(problems, /onNoActions\.instructions must be/);
  assert.match(problems, /onNoActions\.tools must name at least one outside tool/);
  const playbook = { ...acting, projectId: PROJECT, revision: 1, updatedAtEpochMs: 1 };
  const shown = await runTeams(fakeClient({ "playbook.get": { playbook, stateRevision: 1 } }), parseTeamsArgs("playbook-show", ["--project", PROJECT]), noFile);
  assert.match(shown.human, /, comments on yes, on yes an agent does "Tell Dana" outside TermLoop with mcp__chat__send_message\n/);
});

test("playbook show, apply and runtime carry a pull request a step opens", async () => {
  const [review] = EXAMPLE_PLAYBOOK.milestones;
  const fix = { kind: "pullRequest", name: "Opens a fix", teamAgentId: "writer", instructions: "Fix it.", waits: true };
  const opening = { ...EXAMPLE_PLAYBOOK, milestones: [{ ...review, onNoActions: [fix] }] };
  assert.deepEqual(playbookProblems(opening), []);
  const problems = playbookProblems({ ...opening, milestones: [{ ...review, onYesActions: [fix, fix], onNoActions: [{ kind: "pullRequest", name: "x", instructions: "x" }] }] }).join("\n");
  assert.match(problems, /onYesActions: only one pull request per answer/);
  assert.match(problems, /onNoActions\.teamAgentId must name/);
  assert.match(problems, /onNoActions\.waits must be true/);
  const playbook = { ...opening, projectId: PROJECT, revision: 1, updatedAtEpochMs: 1 };
  const shown = await runTeams(fakeClient({ "playbook.get": { playbook, stateRevision: 1 } }), parseTeamsArgs("playbook-show", ["--project", PROJECT]), noFile);
  assert.match(shown.human, /, on no Team agent writer does "Opens a fix" and TermLoop opens a pull request with it, which the change waits for\n/);
  const runtime = {
    activePipelineName: "P", doneTaskIds: [], evaluations: [], pullRequestNeeds: ["runEnvironment"],
    steps: [{ milestoneId: review.id, waitingTaskIds: ["t1"], progress: [] }],
    actionRuns: [{ taskId: "t1", milestoneId: review.id, milestoneTitle: "R", kind: "pullRequest", answer: "no", name: "Opens a fix", headCommit: "a".repeat(40), state: "done", createdAtEpochMs: 1, waits: true, holds: true, pullRequest: { number: 9, url: "https://github.com/acme/widgets/pull/9", baseBranch: "main", state: "open", shared: false } }],
  };
  const told = await runTeams(fakeClient({ "playbook.get": { playbook, stateRevision: 1 }, "playbook.runtime": runtime, "task.list": { items: [] } }), parseTeamsArgs("playbook-runtime", ["--project", PROJECT]), noFile);
  assert.match(told.human, /Opens a fix: #9 to main, open; the change waits for it/);
  assert.match(told.human, /this Project lacks: a run environment that is turned on/);
});

test("playbook show, apply and runtime know a step's exits", async () => {
  const [review, merged, verified] = EXAMPLE_PLAYBOOK.milestones;
  const branching = {
    ...EXAMPLE_PLAYBOOK,
    maxStepEntries: 2,
    changePath: "pullRequestPerChange",
    milestones: [
      { ...review, onNo: { kind: "stop" } },
      merged,
      { ...verified, onYes: { kind: "done" }, onNo: { kind: "goTo", milestoneId: "pr-review" } },
    ],
  };
  // The file keeps what the daemon reads back, and has no local problem.
  const document = playbookDocumentFrom(JSON.stringify(branching));
  assert.deepEqual(document.milestones[2].onNo, { kind: "goTo", milestoneId: "pr-review" });
  assert.equal(document.maxStepEntries, 2);
  assert.equal(document.changePath, "pullRequestPerChange");
  assert.equal("changePath" in playbookDocumentFrom(JSON.stringify(EXAMPLE_PLAYBOOK)), false);
  assert.deepEqual(playbookProblems(document), []);

  const problems = playbookProblems({ ...branching, maxStepEntries: 11, changePath: "toString", milestones: [
    { ...review, onNo: { kind: "goTo", milestoneId: "gone" } },
    { ...merged, onYes: { kind: "goTo", milestoneId: merged.id } },
    { ...verified, onYes: { kind: "stop" } },
  ] }).join("\n");
  assert.match(problems, /maxStepEntries must be/);
  assert.match(problems, /changePath must be one of singleBranch, /);
  assert.match(problems, /step 1 \(pr-review\): onNo\.milestoneId must name a step/);
  assert.match(problems, /step 2 .*: onYes leads to its own step/);
  assert.match(problems, /step 3 .*: onYes\.kind must be one of next, goTo, done/);

  const playbook = { ...branching, projectId: PROJECT, revision: 1, updatedAtEpochMs: 1 };
  const shown = await runTeams(fakeClient({ "playbook.get": { playbook, stateRevision: 1 } }), parseTeamsArgs("playbook-show", ["--project", PROJECT]), noFile);
  const [, first, second, third] = shown.human.split("\n");
  assert.match(shown.human, /Between branches: each change has its own pull request/);
  assert.match(first, /, on no: stop, needs a person$/);
  assert.doesNotMatch(second, /on yes|on no/);
  assert.match(third, /, on yes: done, on no: go to pr-review$/);
  assert.match(shown.human, /into the same step at most 2 times/);

  const runtime = await runTeams(fakeClient({
    "playbook.get": { playbook, stateRevision: 1 },
    "playbook.runtime": {
      processingTaskIds: [], activePipelineName: "PR", evaluation: null, processingTaskId: null, doneTaskIds: [], stateRevision: 1, evaluations: [], steps: [],
      stoppedTasks: [{ taskId: "t1", milestoneId: "pr-review", milestoneTitle: "PR review", reason: "stepAnsweredNo", evidence: "Drops the login check.", stoppedAtEpochMs: 0 }],
    },
    "task.list": { items: [{ id: "t1", title: "Fix login" }] },
  }), parseTeamsArgs("playbook-runtime", ["--project", PROJECT]), noFile);
  assert.match(runtime.human, /0 Tasks walking, 0 done, 1 stopped\./);
  assert.match(runtime.human, /Stopped, needs a person: Fix login \(t1\) at PR review: the step was answered no \(stepAnsweredNo\)/);
});

test("playbook show, apply and runtime know independent lines", async () => {
  const [review, merged, verified] = EXAMPLE_PLAYBOOK.milestones;
  const independent = { ...EXAMPLE_PLAYBOOK, independentLines: true };
  assert.equal(playbookDocumentFrom(JSON.stringify(independent)).independentLines, true);
  assert.equal(playbookDocumentFrom(JSON.stringify(EXAMPLE_PLAYBOOK)).independentLines, true);
  assert.equal(playbookDocumentFrom(JSON.stringify({ ...EXAMPLE_PLAYBOOK, independentLines: false })).independentLines, false);
  assert.match(playbookProblems({ ...independent, independentLines: "yes" }).join("\n"), /independentLines must be true or false/);
  const playbook = { ...independent, revision: 1 };
  const shown = await runTeams(fakeClient({ "playbook.get": { playbook, stateRevision: 1 } }), parseTeamsArgs("playbook-show", ["--project", PROJECT]), noFile);
  assert.match(shown.human, /Lines: independent/);
  const runtime = await runTeams(fakeClient({
    "playbook.get": { playbook, stateRevision: 1 },
    "playbook.runtime": {
      processingTaskIds: [], activePipelineName: "PR", evaluation: null, processingTaskId: null, doneTaskIds: [], stateRevision: 1, evaluations: [], steps: [],
      taskLines: [{ taskId: "t1", lines: [
        { startMilestoneId: null, state: "stopped", milestoneId: review.id },
        { startMilestoneId: merged.id, state: "at", milestoneId: verified.id, startedAtEpochMs: 0 },
        { startMilestoneId: "gone", state: "notFollowed" },
      ] }],
    },
    "task.list": { items: [{ id: "t1", title: "Fix login" }] },
  }), parseTeamsArgs("playbook-runtime", ["--project", PROJECT]), noFile);
  assert.match(runtime.human, /Lines: independent\.\n  Fix login \(t1\)\n    Pull request: stopped at .*, needs a person\n/);
  assert.ok(runtime.human.includes(`    ${merged.title}: at ${verified.title}, started `));
  assert.match(runtime.human, /    gone: not followed, the change was there before its steps were/);
});

test("a recorded result stays visible while a later attempt could not run", async () => {
  const client = fakeClient({
    "playbook.get": { playbook: { revision: 1, activePipelineName: "PR", milestones: [{ id: "a", title: "PR review" }], savedPipelines: [] }, stateRevision: 1 },
    "playbook.runtime": {
      processingTaskIds: [], activePipelineName: "PR", evaluation: null, processingTaskId: null, doneTaskIds: [], stateRevision: 1,
      fixerRuns: [{ id: "f1", taskId: "t1", milestoneId: "a", milestoneTitle: "PR review", teamAgentId: "fixer", teamAgentName: "Mender", headCommit: "a".repeat(40), attempt: 1, startedAtEpochMs: 0, finishedAtEpochMs: 1, outcome: "nothingPushed", reason: "Too large", commands: { ran: 3, failed: 1, lastExitCode: 0 } }],
      evaluations: [{ routineId: "r", taskId: "t1", mode: "waitingForTaskAgent", sessionId: null, sourceSessionId: null, reason: "evaluatorUnavailable" }],
      steps: [{ milestoneId: "a", routineId: "r", waitingTaskIds: ["t1"], agentReports: [], nextAttemptAtEpochMs: null, progress: [{ taskId: "t1", verdict: "blocked", evaluator: "routine", deterministicFallback: null, evidence: "The pull request diff could not be read.", decidedAtEpochMs: 0, nextAttemptAtEpochMs: 0, waitingOn: { kind: "connector", reference: "github" } }] }],
    },
    "task.list": { items: [{ id: "t1", title: "Fix login" }] },
  });
  const output = await runTeams(client, parseTeamsArgs("playbook-runtime", ["--project", PROJECT]), noFile);
  assert.match(output.human, /- Fix login \(t1\): cannot be evaluated: .*\(evaluatorUnavailable\)/);
  assert.match(output.human, /Last result: blocked by routine, waiting on connector github; next check/);
  assert.match(output.human, /Evidence: The pull request diff could not be read\./);
  assert.match(output.human, /Fixer Mender, attempt 1: pushed nothing: Too large\n    Its commands: 3 ran, 1 did not exit with 0, last exit 0/);
});

test("daemon text is printed without control, line-break, or bidi characters", async () => {
  const hostile = "Evil\u001b[2J\u001b]0;pwned\u0007\u009b31m name\u202egnp.exe\r\nsecond";
  assert.equal(plain(hostile), "Evil[2J]0;pwned31m namegnp.exe second");
  const unsafe = /[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069]/;
  const client = fakeClient({ "taskSource.list": { sources: [], pullRequestSources: [pullRequestSource({ name: hostile, trackedBranches: [`dev${"\u001b"}[0m`] })], stateRevision: 1, observationSequence: 0 } });
  const output = await runTeams(client, parseTeamsArgs("source-list", ["--project", PROJECT]), noFile);
  assert.doesNotMatch(output.human, unsafe);
  assert.match(output.human, /Pull-request source Evil\[2J\]0;pwned31m namegnp\.exe second \(src-1\)/);
  const json = safeJson(output.json);
  assert.doesNotMatch(json, unsafe);
  assert.equal(JSON.parse(json).pullRequestSources[0].name, hostile);
  const status = await runTeams(fakeClient(statusResponses({ "project.list": [{ id: PROJECT, name: hostile, folder_path: "/p" }] })), parseTeamsArgs("teams-status", ["--project", PROJECT]), noFile);
  assert.doesNotMatch(status.human, unsafe);
  assert.doesNotMatch(safeJson(status.json), unsafe);
});

test("work commands ask for work from a file, list it, and say why the daemon refused", async () => {
  const params = parseArgs(["work", "start", "--project", PROJECT, "--base", "main", "--title", "Do it", "--agent", "writer", "--file", "ask.md"], {}).params;
  assert.equal(methodFor("work-start"), "agentWork.start");
  assert.throws(() => parseArgs(["work", "start", "--project", PROJECT], {}), /missing --base/);
  const work = {
    id: "w1", projectId: PROJECT, source: "cli", requestedBy: { kind: "local" }, baseBranch: "main", title: "Do\u001b[2J it", instructions: "All of it.",
    teamAgentId: "writer", teamAgentName: "Writer", createdAtEpochMs: 1, state: "queued", waitReason: "projectLimit",
  };
  const client = fakeClient({ "agentWork.start": { accepted: true, work }, "agentWork.list": { work: [work] }, "agentWork.cancel": { cancelled: false, refusal: "alreadyOver", work } });
  await runTeams(client, params, async () => "All of it.\n");
  const { requestId, ...sent } = client.calls[0].params;
  assert.match(requestId, /^[0-9a-f-]{36}$/);
  assert.deepEqual(sent, { projectId: PROJECT, baseBranch: "main", title: "Do it", teamAgentId: "writer", instructions: "All of it.", source: "cli" });
  const listed = await runTeams(client, { command: "work-list", projectId: PROJECT }, noFile);
  assert.match(listed.human, /queued, projectLimit/);
  assert.doesNotMatch(listed.human, /\u001b/);
  await assert.rejects(runTeams(client, { command: "work-cancel", projectId: PROJECT, id: "w1" }, noFile), /alreadyOver/);
  await assert.rejects(runTeams(fakeClient({ "agentWork.start": { accepted: false, refusal: "tooManyOpen" } }), params, async () => "x"), /tooManyOpen/);
});

test("developers lists whose changes a Project works on and turns one on or off", async () => {
  assert.equal(methodFor("developers"), "developer.list");
  assert.throws(() => parseArgs(["developers"], {}), /missing --project/);
  assert.throws(() => parseArgs(["developers", "--project", PROJECT, "--on"], {}), /missing --on <login>/);
  assert.throws(() => parseArgs(["developers", "--project", PROJECT, "--on", "dana", "--off", "octo"], {}), /either --on or --off/);
  const list = (enabled) => ({
    projectId: PROJECT, onlyEnabled: true,
    developers: [
      { login: "Dana", bot: false, enabled, openPullRequests: 1, lastPullRequestAtEpochMs: 0 },
      { login: "octo-bot", bot: true, enabled: false, openPullRequests: 2 },
    ],
  });
  const client = fakeClient({ "developer.list": list(false), "developer.setEnabled": ({ enabled }) => list(enabled) });
  const run = (...options) => runTeams(client, parseArgs(["developers", "--project", PROJECT, ...options], {}).params, noFile);
  const listed = await run();
  assert.match(listed.human, /off Dana: 1 open pull request, latest 1970-01-01T00:00:00.000Z/);
  assert.match(listed.human, /off octo-bot \(bot\): 2 open pull requests/);
  assert.match(listed.human, /Nobody is on/);
  const switched = await run("--on", "dana");
  assert.match(switched.human, /^dana is on\./);
  assert.match(switched.human, /on {2}Dana/);
  assert.deepEqual(switched.json, list(true));
  await run("--off", "dana");
  assert.deepEqual(client.calls, [
    { method: "developer.list", params: { projectId: PROJECT } },
    { method: "developer.setEnabled", params: { projectId: PROJECT, login: "dana", enabled: true } },
    { method: "developer.setEnabled", params: { projectId: PROJECT, login: "dana", enabled: false } },
  ]);
});
