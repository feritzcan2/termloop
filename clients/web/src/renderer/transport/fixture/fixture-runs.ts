import type { AgentRunActivityEntryDto, AgentRunDto, AgentRunGetResult, AgentWorkDto } from "@termloop/contract/current";
import type { RunFilter, RunsPort, RunsResult } from "../../state/runs.js";
import { FIXTURE_ADMIN } from "./fixture-data.js";

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
const HEAD = "7c1e9f04a2b85d36e0f1c2a3b4d5e6f708192a3b";
const PUSHED = "9d5ed678fe57bcca610140957afab571d3b2c1a0";

type Rest = Omit<AgentRunGetResult, "run">;
type Seed = Omit<AgentRunDto, "atEpochMs" | "startedAtEpochMs" | "finishedAtEpochMs"> & Readonly<{ ago: number; took?: number; /** Nobody knows when it started, or it has not. */ unstarted?: true; did?: Did; detail?: Rest }>;

const REVIEWER = { teamAgentId: "pr-reviewer", agentName: "PR Reviewer", provider: "claude" } as const;
const VERIFIER = { teamAgentId: "environment-verifier", agentName: "Environment Verifier", provider: "claude", model: "opus" } as const;
const NOTES = { teamAgentId: "agent-release-notes", agentName: "Release Notes Checker", provider: "codex" } as const;
const FIXER = { teamAgentId: "agent-code-fixer", agentName: "Code Fixer", provider: "claude" } as const;
const OWNER = { kind: "request", projectId: "proj-payments", teamAgentId: "agent-product-owner", agentName: "Product Owner", provider: "claude", channelName: "payments-ideas" } as const;
const ASKED_REVIEW = "Is the code good?\n\n- It does what its title says.\n- It has a test for what it changes.\n- Nothing in it should block merging.";

const ERRORS = Array.from({ length: 9 }, (_, index) => `src/ledger/Posting.cs(${41 + index * 7},17): error CS0246: The type or namespace name 'LedgerEntry' could not be found`).join("\n");

/** What an agent did, by how long before the end of the run or now. */
const did = (...entries: readonly (Omit<AgentRunActivityEntryDto, "atEpochMs" | "finishedAtEpochMs"> & Readonly<{ ago: number; took?: number }>)[]) => entries;
type Did = ReturnType<typeof did>;

const SETTING_UP: Did = did(
  { kind: "said", text: "The repository is a Gradle build for Android. I look at which Java and SDK it asks for.", ago: 8 * MINUTE + 40_000 },
  { kind: "command", text: "cat build.gradle.kts gradle/wrapper/gradle-wrapper.properties", output: "distributionUrl=https\\://services.gradle.org/distributions/gradle-9.2-bin.zip", exitCode: 0, ago: 8 * MINUTE + 30_000, took: 400 },
  { kind: "command", text: "./gradlew --version", output: "ERROR: JAVA_HOME is not set and no 'java' command could be found in your PATH.", exitCode: 1, ago: 8 * MINUTE, took: 1_200 },
  { kind: "said", text: "Java is missing. The build asks for 25, so I install that one.", ago: 7 * MINUTE + 50_000 },
  { kind: "command", text: "apt-get install -y openjdk-25-jdk-headless", output: "Setting up openjdk-25-jre-headless:arm64 ...\nSetting up openjdk-25-jdk-headless:arm64 ...\nProcessing triggers for libc-bin ...", exitCode: 0, ago: 7 * MINUTE + 40_000, took: 64_000 },
  { kind: "command", withheld: true, exitCode: 0, ago: 6 * MINUTE, took: 900 },
  { kind: "submission", text: "./gradlew test", answer: "refused", reason: "the tests need the Android SDK", output: `${ERRORS}\nBUILD FAILED in 48s`, ago: 5 * MINUTE + 30_000, took: 108_000 },
  { kind: "said", text: "The server has no Android SDK yet. I add it to the setup and try again.", ago: 3 * MINUTE + 20_000 },
  { kind: "command", text: "sdkmanager --install 'platforms;android-36' 'build-tools;36.0.0'", output: "[=======================================] 100% Unzipping...", exitCode: 0, ago: 3 * MINUTE, took: 95_000 },
);
const REVIEWING: Did = did(
  { kind: "said", text: "I read the change first, then run its tests.", ago: 2 * MINUTE + 40_000 },
  { kind: "command", text: "git diff --stat origin/development...HEAD", output: " src/webhooks/retry.ts      | 38 +++++++++++++++++-----\n src/webhooks/retry.test.ts | 51 ++++++++++++++++++++++++++++++\n 2 files changed, 82 insertions(+), 7 deletions(-)", exitCode: 0, ago: 2 * MINUTE + 30_000, took: 300 },
  { kind: "command", text: "pnpm test src/webhooks", output: " Test Files  1 passed (1)\n      Tests  9 passed (9)", exitCode: 0, ago: 2 * MINUTE, took: 21_000 },
);
const TOLD: Did = did(
  { kind: "tool", text: "Read", count: 3, inputs: [{ name: "file_path", text: "docs/releases/4.12.md" }, { name: "file_path", text: "docs/channels.md" }, { name: "file_path", text: "README.md" }], ago: 33_000, took: 2_000 },
  { kind: "tool", server: "Slack", text: "search channels", inputs: [{ name: "query", text: "releases" }], ago: 28_000, took: 900 },
  { kind: "tool", server: "Slack", text: "send message", failed: 1, inputs: [{ name: "channel", text: "releases" }, { name: "message", text: "Merged #405" }], ago: 24_000, took: 700 },
  { kind: "tool", server: "Slack", text: "send message", inputs: [{ name: "channel_id", text: "C0RELEASES" }, { name: "message", text: "Merged #405: Payments API now charges cross-border fees per transaction.\n\nIt changes three things:\n- fees are part of each transaction\n- the monthly fee line is gone\n- refunds give the fee back" }], ago: 18_000, took: 1_100 },
  { kind: "tool", server: "Slack", text: "send message", withheld: true, ago: 12_000, took: 800 },
  { kind: "said", text: "The release channel knows about #405. I wrote it once more to the fees channel.", ago: 3_000 },
);
const REVIEWED: Did = did(
  { kind: "command", text: "pnpm test src/payout", output: " FAIL  src/payout/schedule.test.ts > in another time zone\n      Tests  1 failed | 11 passed (12)", exitCode: 1, ago: 3 * MINUTE, took: 34_000 },
  { kind: "said", text: "The day is wrong for a merchant in another time zone.", ago: 60_000 },
);

/** One run of every kind and result, over a few days and two Projects. */
const SEEDS: readonly Seed[] = [
  { id: "run-01", kind: "check", projectId: "proj-payments", ...REVIEWER, result: "running", outcome: "running", taskId: "task-webhook", title: "Retry webhook delivery with jitter", pullRequestNumber: 409, stepTitle: "PR review", ago: 3 * MINUTE, did: REVIEWING, detail: { asked: ASKED_REVIEW, commit: HEAD, commands: { ran: 2, failed: 0, lastExitCode: 0 } } },
  { id: "run-02", kind: "fix", projectId: "proj-mobile", ...FIXER, result: "running", outcome: "running", taskId: "task-push", title: "Deep-link push notifications to the order screen", pullRequestNumber: 233, stepTitle: "PR review", ago: 11 * MINUTE, detail: { asked: "The link opens the order list when the order is archived.", commit: HEAD, attempt: 2 } },
  { id: "run-03", kind: "check", projectId: "proj-payments", ...REVIEWER, result: "no", outcome: "blocked", taskId: "task-payout", title: "Expose payout schedule in the merchant API", pullRequestNumber: 412, stepTitle: "PR review", ago: 25 * MINUTE, took: 4 * MINUTE + 12_000, did: REVIEWED, detail: {
    asked: ASKED_REVIEW, commit: HEAD, evidence: "The schedule is returned in the server's time zone, so a merchant elsewhere reads the wrong day. payout/schedule.ts:48 formats it without a zone.",
    criteria: [{ criterion: "It does what its title says.", status: "unmet", evidence: "The day is wrong for a merchant in another time zone." }, { criterion: "It has a test for what it changes.", status: "met", evidence: "schedule.test.ts covers a weekly and a monthly schedule." }, { criterion: "Nothing in it should block merging.", status: "unknown", evidence: "CI had not finished." }],
    commands: { ran: 6, failed: 1, lastExitCode: 0 },
  } },
  { id: "run-04", kind: "action", projectId: "proj-payments", agentName: "Claude", provider: "claude", result: "yes", outcome: "done", taskId: "task-fees", title: "Charge cross-border fees per transaction", pullRequestNumber: 405, stepTitle: "Merged to development", actionName: "Tell the release channel", ago: 52 * MINUTE, took: 38_000, did: TOLD, detail: { asked: "Write one line to the release channel: which pull request was merged, and what it changes.", summary: "Wrote one line to the release channel.", answer: "yes", commit: HEAD } },
  { id: "run-05", kind: "check", projectId: "proj-payments", ...VERIFIER, result: "waiting", outcome: "waiting", taskId: "task-fees", title: "Charge cross-border fees per transaction", pullRequestNumber: 405, stepTitle: "Verified on dev", ago: 80 * MINUTE, took: 2 * MINUTE, detail: { asked: "Does it work on the dev site?", evidence: "The dev site still serves the build from before this merge.", commit: HEAD, readingOnly: true } },
  { id: "run-06", kind: "check", projectId: "proj-mobile", ...NOTES, result: "yes", outcome: "passed", taskId: "task-offline", title: "Queue order edits while offline", pullRequestNumber: 241, stepTitle: "Release note written", ago: 3 * HOUR, took: 51_000, detail: { asked: "Is there a release note that describes this change?", evidence: "docs/releases/4.12.md describes the offline list.", commit: HEAD } },
  { id: "run-07", kind: "fix", projectId: "proj-payments", ...FIXER, result: "yes", outcome: "pushed", taskId: "task-payout", title: "Expose payout schedule in the merchant API", pullRequestNumber: 412, stepTitle: "PR review", ago: DAY + 40 * MINUTE, took: 9 * MINUTE, detail: { asked: "The schedule leaves out paused payouts.", summary: "List paused payouts too", commit: HEAD, pushedCommit: PUSHED, attempt: 1, commands: { ran: 9, failed: 2, lastExitCode: 0 } } },
  { id: "run-08", kind: "action", projectId: "proj-payments", agentName: "Claude", provider: "claude", result: "failed", outcome: "unclear", taskId: "task-rates", title: "Round settlement totals with banker's rounding", pullRequestNumber: 395, stepTitle: "Merged to development", actionName: "Move the ticket", ago: DAY + 2 * HOUR, took: 3 * MINUTE, detail: { asked: "Move the ticket to Ready for test.", actionReason: "timedOut", answer: "yes", commit: HEAD } },
  { id: "run-09", kind: "check", projectId: "proj-payments", ...VERIFIER, result: "failed", outcome: "interrupted", taskId: "task-rates", title: "Round settlement totals with banker's rounding", pullRequestNumber: 395, stepTitle: "Verified on dev", ago: DAY + 4 * HOUR, took: 70_000, detail: { asked: "Does it work on the dev site?", evidence: "The server stopped before this check ended." } },
  { id: "run-10", kind: "work", projectId: "proj-mobile", ...FIXER, result: "no", outcome: "nothingToSubmit", title: "The receipts list is empty after a sign-out", stepTitle: "Works on the dev site?", actionName: "Opens a fix pull request", workState: "nothingToSubmit", ago: 2 * DAY + HOUR, took: 6 * MINUTE, detail: { workflow: { milestoneTitle: "Works on the dev site?", answer: "no", pullRequestNumber: 335 }, answer: "no", finding: "notCausedByChange", detail: "The dev site was being restarted when it was checked.", baseBranch: "main", commit: HEAD, commands: { ran: 3, failed: 0, lastExitCode: 0 } } },
  { id: "run-30", kind: "work", projectId: "proj-mobile", ...FIXER, result: "no", outcome: "nothingToSubmit", title: "Describe the offline order queue", stepTitle: "Works on the dev site?", actionName: "Writes the documentation", workState: "nothingToSubmit", ago: 2 * DAY + 2 * HOUR, took: 4 * MINUTE, detail: { workflow: { milestoneTitle: "Works on the dev site?", answer: "yes", pullRequestNumber: 241 }, answer: "yes", detail: "docs/offline.md already describes the queue and its limit of 50 edits, so there is nothing to change.", baseBranch: "main", commit: HEAD, commands: { ran: 5, failed: 0, lastExitCode: 0 } } },
  { id: "run-11", kind: "check", projectId: "proj-payments", teamAgentId: "agent-log-reader", agentName: "Log Reader", provider: "codex", result: "no", outcome: "rewound", title: "Read the exchange rate once a day", pullRequestNumber: 1102, stepTitle: "Quiet in the logs", ago: 5 * DAY, took: 3 * MINUTE + 5_000, detail: { evidence: "The rate is read on every request again: 4,112 reads in the last hour.", asked: "Are the logs quiet since this change was deployed?" } },
  { ...OWNER, id: "run-21", result: "waiting", outcome: "queued", requestId: "req-search", title: "Search payments by order number", ago: MINUTE, unstarted: true },
  { ...OWNER, id: "run-22", result: "running", outcome: "running", requestId: "req-statement", title: "Let merchants choose the text on card statements", ago: 2 * MINUTE, detail: { conversation: "continued" } },
  { ...OWNER, id: "run-23", result: "waiting", outcome: "asked", requestId: "req-reminders", title: "Remind customers before their card expires", ago: 41 * MINUTE, took: 3 * MINUTE + 8_000 },
  { ...OWNER, id: "run-24", result: "waiting", outcome: "defined", requestId: "req-partial-refunds", title: "Refund part of a payment", ago: 5 * HOUR, took: 4 * MINUTE + 2_000, detail: { conversation: "continued" } },
  { ...OWNER, id: "run-25", result: "failed", outcome: "failed", requestFailure: "agentStopped", requestId: "req-webhook", title: "Tell merchants when a webhook keeps failing", ago: 7 * HOUR, took: 21_000 },
  { ...OWNER, id: "run-26", result: "failed", outcome: "failed", requestFailure: "noAnswer", requestId: "req-partial-refunds", title: "Refund part of a payment", ago: 2 * DAY + 20 * MINUTE, took: 2 * MINUTE, detail: { conversation: "startedOver" } },
  { id: "run-28", kind: "containerHelp", projectId: "proj-payments", agentName: "Claude", provider: "claude", result: "yes", outcome: "replied", title: "Why do runs wait?", ago: 6 * HOUR, took: 47_000, detail: { asked: "Why do runs wait?", summary: "Docker has 7.8 GB and one run of Payments API needs 3.4 GB, so two fit." } },
  { id: "run-29", kind: "work", projectId: "proj-payments", ...FIXER, result: "waiting", outcome: "queued", title: "Show the payout day in the merchant's own time zone", workState: "queued", ago: 4 * MINUTE, unstarted: true, detail: { asked: "Show the payout day in the merchant's own time zone.", waitReason: "engineRestarting", baseBranch: "main" } },
  { id: "setup-mobile", kind: "setup", projectId: "proj-mobile", agentName: "Environment setup", provider: "claude", result: "running", outcome: "running", ago: 9 * MINUTE, did: [...SETTING_UP, { kind: "command", text: "./gradlew test --offline", ago: 72_000 }], detail: { commands: { ran: 5, failed: 1, lastExitCode: 0 } } },
  { id: "setup-checkout", kind: "setup", projectId: "proj-checkout", agentName: "Environment setup", provider: "claude", result: "failed", outcome: "failed", ago: 4 * HOUR, took: 9 * MINUTE, did: SETTING_UP.slice(0, 7), detail: { summary: "The tests need an Android SDK license that a person has to accept.", commands: { ran: 4, failed: 1, lastExitCode: 0 } } },
  { id: "setup-payments", kind: "setup", projectId: "proj-payments", agentName: "Environment setup", provider: "claude", result: "yes", outcome: "done", ago: 6 * DAY, took: 11 * MINUTE, did: [...SETTING_UP, { kind: "submission", text: "./gradlew test", answer: "accepted", ago: 70_000, took: 66_000 }], detail: { commands: { ran: 5, failed: 1, lastExitCode: 0 } } },
  { id: "help-review", kind: "stepHelp", projectId: "proj-notify", agentName: "Claude", provider: "claude", result: "running", outcome: "running", title: "Code review", stepTitle: "Code review", ago: 3 * MINUTE, did: [{ kind: "command", text: "npm ci", ago: 2 * MINUTE, took: 40_000 }], detail: { commands: { ran: 1, failed: 0, lastExitCode: 0 } } },
  // From before turns were kept.
  { ...OWNER, id: "run-27", result: "waiting", outcome: "defined", requestId: "req-export", title: "Export settlements as CSV", ago: 5 * DAY - 12 * MINUTE, took: 0, unstarted: true },
  // From before anything but the record itself was kept.
  { id: "run-12", kind: "check", projectId: "proj-payments", teamAgentId: "agent-gone", provider: "claude", result: "yes", outcome: "passed", title: "Drop the old currency table", stepTitle: "Reviewed", ago: 61 * DAY, took: 2 * MINUTE },
];

function read({ ago, took, unstarted, did: entries, detail, ...run }: Seed, now: number): AgentRunGetResult {
  const startedAtEpochMs = now - ago;
  const end = took === undefined ? now : startedAtEpochMs + took;
  const activity = entries && { leftOut: 0, entries: entries.map(({ ago: before, took: lasted, ...entry }) => ({ ...entry, atEpochMs: end - before, ...(lasted === undefined ? {} : { finishedAtEpochMs: end - before + lasted }) })) };
  const open = activity?.entries.find((entry) => entry.kind !== "said" && entry.finishedAtEpochMs === undefined);
  return { ...detail, ...(activity ? { activity } : {}), run: { ...run, ...(open ? { now: { kind: "command", sinceEpochMs: open.atEpochMs, command: open.text! } } : {}), atEpochMs: startedAtEpochMs, ...(unstarted ? {} : { startedAtEpochMs }), ...(took === undefined ? {} : { finishedAtEpochMs: startedAtEpochMs + took }) } };
}

const WORK_OUTCOMES = {
  queued: ["waiting", "queued"], preparing: ["running", "preparing"], working: ["running", "running"], pushedAndOpened: ["yes", "pullRequestOpened"],
  nothingToSubmit: ["no", "nothingToSubmit"], failed: ["failed", "failed"], cancelled: ["failed", "cancelled"],
} as const;

function workRun(work: AgentWorkDto): AgentRunGetResult {
  const [result, outcome] = WORK_OUTCOMES[work.state];
  const { id, projectId, title, teamAgentId, startedAtEpochMs, finishedAtEpochMs, pullRequestNumber, taskId, summary, detail, commands, branch, pushedCommit, failure, waitReason } = work;
  return {
    run: {
      id, kind: "work", projectId, result, outcome, atEpochMs: work.createdAtEpochMs, title, teamAgentId, agentName: work.teamAgentName, provider: "claude", workState: work.state,
      ...(startedAtEpochMs ? { startedAtEpochMs } : {}), ...(finishedAtEpochMs ? { finishedAtEpochMs } : {}), ...(pullRequestNumber ? { pullRequestNumber } : {}), ...(taskId ? { taskId } : {}),
    },
    asked: work.instructions, requestedBy: work.requestedBy ?? FIXTURE_ADMIN, source: work.source, baseBranch: work.baseBranch,
    ...(summary ? { summary } : {}), ...(detail ? { detail } : {}), ...(commands ? { commands } : {}), ...(branch ? { branch } : {}), ...(pushedCommit ? { pushedCommit } : {}), ...(failure ? { failure } : {}), ...(waitReason ? { waitReason } : {}),
  };
}

/** All of them, the newest first. */
export function fixtureRuns(now: number, work: readonly AgentWorkDto[] = []): readonly AgentRunGetResult[] {
  return [...SEEDS.map((seed) => read(seed, now)), ...work.map(workRun)].sort((left, right) => right.run.atEpochMs - left.run.atEpochMs);
}

function matches(run: AgentRunDto, { projectId, agentId, taskId, result }: RunFilter): boolean {
  return (!projectId || run.projectId === projectId) && (!agentId || run.teamAgentId === agentId) && (!taskId || run.taskId === taskId) && (!result || run.result === result);
}

/** A viewer is not sent what an agent said, ran and saw. */
function shownTo(admin: boolean, { activity, ...detail }: AgentRunGetResult): AgentRunGetResult {
  if (admin) return { ...detail, ...(activity ? { activity } : {}) };
  const { now, ...run } = detail.run;
  return { ...detail, run: { ...run, ...(now ? { now: { kind: now.kind, sinceEpochMs: now.sinceEpochMs } } : {}) } };
}

/** The runs in memory, paged as the server pages them. */
export function fixtureRunsPort(admin: boolean, now: () => number, work: () => readonly AgentWorkDto[], none = false): RunsPort {
  const at = now();
  const settle = <T>(value: RunsResult<T>) => new Promise<RunsResult<T>>((resolve) => setTimeout(() => resolve(value), 200));
  return {
    list: (filter, { limit, cursor }) => {
      const runs = (none ? [] : fixtureRuns(at, work())).map((run) => shownTo(admin, run).run).filter((run) => matches(run, filter));
      const over = runs.filter((run) => run.finishedAtEpochMs !== undefined);
      const start = cursor === undefined ? 0 : Number(cursor);
      return settle({ ok: true, value: {
        current: cursor === undefined ? runs.filter((run) => run.finishedAtEpochMs === undefined) : [], entries: over.slice(start, start + limit),
        ...(cursor === undefined ? { total: runs.length } : {}),
        ...(over.length > start + limit ? { nextCursor: String(start + limit) } : {}),
      } });
    },
    get: ({ projectId, kind, id }) => {
      const found = fixtureRuns(at, work()).find(({ run }) => run.id === id && run.kind === kind && run.projectId === projectId);
      return settle(found ? { ok: true, value: shownTo(admin, found) } : { ok: false, message: "The server has no such run. It keeps the newest ones only." });
    },
  };
}
