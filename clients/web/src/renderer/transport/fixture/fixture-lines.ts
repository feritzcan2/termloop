import type { PlaybookTaskLineDto } from "@termloop/contract/current";
import type { AnswerSpec, ChangeSpec, MilestoneSpec, ProjectSpec } from "./fixture-builders.js";

/** Projects whose workflow is several lines that start by themselves, and
    every state a change can have on one. */

const M = 60_000;
const H = 60 * M;
const D = 24 * H;

type LineSpec = readonly [state: PlaybookTaskLineDto["state"], startedAgo?: number, milestoneId?: string];
export const on = (starts: readonly (string | null)[], now: number, states: readonly LineSpec[]): PlaybookTaskLineDto[] => states.map(([state, ago, milestoneId], at) => ({
  startMilestoneId: starts[at]!, state, ...(milestoneId ? { milestoneId } : {}), ...(ago === undefined ? {} : { startedAtEpochMs: now - ago }),
}));

export const answered = (verdict: AnswerSpec["verdict"], evidence: string, atEpochMs: number, more: Partial<AnswerSpec> = {}): AnswerSpec => ({ verdict, evidence, decidedAtEpochMs: atEpochMs, nextAttemptAtEpochMs: null, ...more });

export const oid = (seed: number) => seed.toString(16).padStart(2, "0").repeat(20);

function orders(now: number): ProjectSpec {
  const starts = [null, "merged-dev", "on-master"];
  const milestones: readonly MilestoneSpec[] = [
    { id: "pr-review", title: "PR review", teamAgentId: "pr-reviewer", completeWhen: "The diff was reviewed and has no blocking problems.", onNo: { kind: "stop" } },
    {
      id: "release-note", title: "Release note written?", teamAgentId: "pr-reviewer", completeWhen: "A user-visible change has a release note under docs/releases.",
      fixerTeamAgentId: "agent-code-fixer", fixerJob: { jobId: "job-release-note", name: "Write the release note", instructions: "Add the missing release note." }, onNo: { kind: "goTo", milestoneId: "pr-review" },
    },
    {
      id: "merged-dev", title: "Merged to development", check: { kind: "changeReachedBranch", baseBranch: "development" },
      onYesActions: [{ kind: "agent", name: "Message the developer", teamAgentId: "pr-reviewer", continuesStep: "pr-review", instructions: "Say that the change reached development, with its link, and what you noted in the review.", recipient: "developer", tools: ["mcp__claude_ai_Slack__find_user", "mcp__claude_ai_Slack__send_message"] }],
    },
    {
      id: "works-dev", title: "Works on development?", teamAgentId: "environment-verifier", completeWhen: "The change is live on the development environment and does what its pull request says.",
      onNoActions: [{ kind: "pullRequest", jobId: "repair", name: "Repair it", teamAgentId: "agent-code-fixer", instructions: "Repair what this change broke on development.", waits: true }],
      // The same agent as the review, but it starts fresh.
      onYesActions: [{ kind: "agent", name: "Post a summary", teamAgentId: "pr-reviewer", instructions: "Write in #orders what this change means for the people who use the API.", tools: ["mcp__claude_ai_Slack__send_message"] }],
    },
    { id: "on-master", title: "On master", check: { kind: "changeReachedBranch", baseBranch: "master" } },
  ];
  const pull = (number: number, headBranch: string, author: string) => ({ owner: "acme", repository: "orders-api", number, headBranch, baseBranch: "development", author });
  const told = (at: number, login: string, name: string): NonNullable<ChangeSpec["actionRuns"]> => [{
    id: `tell-${at}`, milestoneId: "merged-dev", milestoneTitle: "Merged to development", kind: "agent", answer: "yes", name: "Message the developer", headCommit: oid(17), state: "done", message: "Told them that it reached development.", sentTo: { login, name, service: "Slack" }, createdAtEpochMs: at, finishedAtEpochMs: at + M,
  }];
  const reached = (branch: string, seed: number, ago: number, number: number) => ({ branch, commit_oid: oid(seed), pull_request_number: number, landed_at_epoch_ms: now - ago });
  const changes: ChangeSpec[] = [
    {
      taskId: "task-orders-limit", title: "Limit order size per customer", createdAtEpochMs: now - 3 * D, at: "works-dev", evaluating: true,
      pullRequest: pull(312, "feat/ORD-88-order-limit", "mira-k"), landings: [reached("development", 21, 14 * M, 312)],
      answers: { "pr-review": answered("blocked", "The limit is read once at start, so a changed limit needs a restart. Nothing tests a customer without a limit.", now - 5 * H, { pullRequestNumber: 312 }) },
      actionRuns: told(now - 13 * M, "mira-k", "Mira Koch"),
      lines: on(starts, now, [["stopped", 3 * D, "pr-review"], ["at", 14 * M, "works-dev"], ["notStarted"]]),
      stopped: { milestoneId: "pr-review", milestoneTitle: "PR review", reason: "stepAnsweredNo", evidence: "The limit is read once at start, so a changed limit needs a restart.", stoppedAtEpochMs: now - 5 * H },
    },
    {
      taskId: "task-orders-refund", title: "Return the refund id with every order", createdAtEpochMs: now - 9 * D, at: "works-dev",
      pullRequest: pull(301, "feat/ORD-71-refund-id", "devon"), landings: [reached("development", 22, 6 * D, 301), reached("master", 23, 2 * D, 305)],
      answers: {
        "pr-review": answered("passed", "Small and safe. The new field is optional and covered by tests.", now - 7 * D, { pullRequestNumber: 301 }),
        "release-note": answered("passed", "docs/releases/next.md names the new field.", now - 7 * D + H),
        "works-dev": answered("blocked", "GET /orders/{id} answers without the refund id for orders older than May, because the backfill did not run there.", now - 5 * D, { evaluator: "routine" }),
      },
      actionRuns: [
        { id: "repair-301", milestoneId: "works-dev", milestoneTitle: "Works on development?", kind: "pullRequest", answer: "no", name: "Repair it", headCommit: oid(22), state: "done", waits: true, holds: true, createdAtEpochMs: now - 5 * D, finishedAtEpochMs: now - 5 * D + H, pullRequest: { number: 308, url: "https://github.com/acme/orders-api/pull/308", baseBranch: "development", state: "closedUnmerged", shared: false } },
        ...told(now - 6 * D, "devon", "Devon Reyes"),
      ],
      lines: on(starts, now, [["done", 9 * D], ["at", 6 * D, "works-dev"], ["done", 2 * D]]),
    },
    {
      taskId: "task-orders-export", title: "Export orders as CSV", createdAtEpochMs: now - 40 * M, at: "pr-review", evaluating: true,
      pullRequest: pull(315, "feat/ORD-93-csv", "lea"), answers: {}, lines: on(starts, now, [["at", 40 * M, "pr-review"], ["notStarted"], ["notStarted"]]),
    },
    {
      taskId: "task-orders-index", title: "Add an index for open orders", createdAtEpochMs: now - 6 * D, at: "done",
      pullRequest: pull(309, "fix/ORD-80-index", "devon"), landings: [reached("development", 24, 4 * D, 309), reached("master", 25, D, 311)],
      answers: {
        "pr-review": answered("passed", "The index matches the query and is built without a lock.", now - 5 * D),
        "release-note": answered("passed", "Not visible to users, so no note is needed.", now - 5 * D + H),
        "works-dev": answered("passed", "The list of open orders answers in 40 ms instead of 900 ms.", now - 4 * D + 2 * H),
      },
      actionRuns: told(now - 4 * D, "devon", "Devon Reyes"), lines: on(starts, now, [["done", 6 * D], ["done", 4 * D], ["done", D]]),
    },
    {
      taskId: "task-orders-currency", title: "Store the currency with each line", createdAtEpochMs: now - 30 * D, at: "done",
      pullRequest: pull(266, "feat/ORD-40-currency", "mira-k"), landings: [reached("development", 26, 20 * D, 266)],
      answers: { "pr-review": answered("passed", "Reads well. Old rows keep the shop's currency.", now - 21 * D), "release-note": answered("passed", "Named in docs/releases/may.md.", now - 21 * D + H) },
      actionRuns: [{ id: "tell-266", milestoneId: "merged-dev", milestoneTitle: "Merged to development", kind: "agent", answer: "yes", name: "Message the developer", headCommit: oid(26), state: "failed", reason: "agentReportedFailure", message: "Could not find mira-k in Slack", createdAtEpochMs: now - 20 * D, finishedAtEpochMs: now - 20 * D + M }],
      lines: on(starts, now, [["done", 30 * D], ["notFollowed", 20 * D], ["notStarted"]]),
    },
    {
      taskId: "task-orders-note", title: "Let a buyer add a note", createdAtEpochMs: now - 2 * D, at: "release-note",
      pullRequest: pull(313, "feat/ORD-90-note", "lea"),
      answers: { "pr-review": answered("passed", "Input is cleaned and its length is limited.", now - D), "release-note": answered("blocked", "Buyers see the new field, but docs/releases has no note about it.", now - 30 * M) },
      fixerRuns: [{ milestoneId: "release-note", milestoneTitle: "Release note written?", teamAgentId: "agent-code-fixer", teamAgentName: "Code Fixer", attempt: 1, headCommit: oid(18), outcome: "inProgress", startedAtEpochMs: now - 5 * M }],
      lines: on(starts, now, [["at", 2 * D, "release-note"], ["notStarted"], ["notStarted"]]),
    },
  ];
  return { id: "proj-orders", name: "Orders API", folder: "/srv/termloop/repos/orders-api", pipelineName: "Pull request to production", trackedBranches: ["development", "master"], changePath: "releasePullRequest", independentLines: true, milestones, changes,
    everyone: true, developers: [
      { login: "mira-k", bot: false, enabled: true, lastPullRequestAtEpochMs: now - 3 * D, contacts: [{ service: "Slack", name: "Mira Koch", source: "found" }] },
      { login: "devon", bot: false, enabled: true, lastPullRequestAtEpochMs: now - 6 * D, contacts: [{ service: "Slack", name: "Devon Reyes", source: "admin" }] },
      { login: "lea", bot: false, enabled: true, lastPullRequestAtEpochMs: now - 2 * D },
    ],
  };
}

/** One branch, and nothing after it. */
function search(now: number): ProjectSpec {
  const starts = [null, "merged-main"];
  return {
    id: "proj-search", name: "Search Service", folder: "/srv/termloop/repos/search", pipelineName: "Main only", trackedBranches: ["main"], changePath: "singleBranch", independentLines: true,
    milestones: [
      { id: "ci", title: "CI is green", check: { kind: "pullRequestChecksPassing", baseBranch: null } },
      { id: "approved", title: "Release approved", gate: "human", approver: "Dana", teamAgentId: "pr-reviewer" },
      {
        id: "merged-main", title: "Merged to main", check: { kind: "changeReachedBranch", baseBranch: "main" },
        onYesActions: [{ kind: "agent", name: "Bring it to the release branch", instructions: "Cherry-pick this change onto release and open a pull request there. Do not merge it.", tools: [], repository: true }],
      },
      { id: "no-errors", title: "No new errors in the logs?", teamAgentId: "environment-verifier", completeWhen: "The logs show no new error since the change was deployed.", onNo: { kind: "stop" } },
    ],
    changes: [
      {
        taskId: "task-search-synonyms", title: "Find words with the same meaning", createdAtEpochMs: now - D, at: "approved",
        pullRequest: { owner: "octo", repository: "search", number: 58, headBranch: "synonyms", baseBranch: "main", author: "devon" },
        answers: { ci: answered("passed", "All 14 checks passed.", now - 20 * H) }, lines: on(starts, now, [["at", D, "approved"], ["notStarted"]]),
      },
      {
        taskId: "task-search-paging", title: "Page through long results", createdAtEpochMs: now - 4 * D, at: "no-errors",
        pullRequest: { owner: "octo", repository: "search", number: 55, headBranch: "paging", baseBranch: "main", author: "lea" }, landings: [{ branch: "main", commit_oid: oid(31), pull_request_number: 55, landed_at_epoch_ms: now - 3 * H }],
        answers: {
          ci: answered("passed", "All 14 checks passed.", now - 3 * D), approved: answered("passed", "Dana approved it on the pull request.", now - 4 * H, { evaluator: "routine" }),
          "no-errors": answered("waiting", "The change is live since 40 minutes and nobody has paged through results yet.", now - 20 * M, { nextAttemptAtEpochMs: now + 40 * M }),
        },
        actionRuns: [{ id: "pick-55", milestoneId: "merged-main", milestoneTitle: "Merged to main", kind: "agent", answer: "yes", name: "Bring it to the release branch", headCommit: oid(31), state: "done", message: "Cherry-picked the change without conflicts and opened a pull request to release.", createdAtEpochMs: now - 3 * H, finishedAtEpochMs: now - 3 * H + 6 * M, pullRequests: [{ number: 57, url: "https://github.com/octo/search/pull/57" }] }],
        lines: on(starts, now, [["done", 4 * D], ["at", 3 * H, "no-errors"]]),
      },
      {
        taskId: "task-search-typos", title: "Forgive typing mistakes", createdAtEpochMs: now - 5 * D, at: "no-errors",
        pullRequest: { owner: "octo", repository: "search", number: 52, headBranch: "typos", baseBranch: "main", author: "devon" }, landings: [{ branch: "main", commit_oid: oid(32), pull_request_number: 52, landed_at_epoch_ms: now - 6 * H }],
        answers: {
          ci: answered("passed", "All 14 checks passed.", now - 4 * D), approved: answered("passed", "Dana approved it on the pull request.", now - 7 * H, { evaluator: "routine" }),
          "no-errors": answered("waiting", "The logs could not be read.", now - 25 * M, {
            nextAttemptAtEpochMs: now + 35 * M, technicalError: { message: "New Relic is not connected to the server's Claude account, so the logs could not be read.", needs: "New Relic", sinceEpochMs: now - 6 * H },
          }),
        },
        actionRuns: [{ id: "pick-52", milestoneId: "merged-main", milestoneTitle: "Merged to main", kind: "agent", answer: "yes", name: "Bring it to the release branch", headCommit: oid(32), state: "failed", reason: "githubNotConnected", createdAtEpochMs: now - 6 * H, finishedAtEpochMs: now - 6 * H + M }],
        lines: on(starts, now, [["done", 5 * D], ["at", 6 * H, "no-errors"]]),
      },
    ],
  };
}

/** Eight steps with every kind of way out. */
function notify(now: number): ProjectSpec {
  const starts = [null, "merged-dev"];
  const title = "Send a digest instead of single mails";
  return {
    id: "proj-notify", name: "Notifications", folder: "/srv/termloop/repos/notify", pipelineName: "Careful", trackedBranches: ["development"], independentLines: true,
    milestones: [
      { id: "ci", title: "CI is green", check: { kind: "pullRequestChecksPassing", baseBranch: null } },
      { id: "small", title: "Only text or settings?", teamAgentId: "pr-reviewer", trials: [{ state: "open" }], onYes: { kind: "goTo", milestoneId: "approved" }, onNo: { kind: "goTo", milestoneId: "review" } },
      { id: "review", title: "Code review", teamAgentId: "pr-reviewer", trials: [{ state: "helping" }], fixerTeamAgentId: "agent-code-fixer", fixerJob: { jobId: "fix", name: "Fix what the review found", instructions: "Fix it." }, onNo: { kind: "stop" } },
      { id: "tests", title: "Do tests cover what this change adds, including its error paths?", teamAgentId: "pr-reviewer", trials: [{
        state: "done", usualSeconds: 240, usualMemoryMb: 1_900, proposal: "Say in the question whether a snapshot counts as a test.",
        way: { commands: [{ command: "npm ci", downloads: true }, { command: "npx jest --runInBand --testTimeout=20000 --testPathIgnorePatterns 'cloud|legacy'" }], needs: ["Node.js 22"], seenAtCommit: oid(77),
          leftOut: [
            { tests: "Tests of the cloud mail store", count: 7, reason: "cannotRunHere", why: "They need a sign-in to a cloud service.", filter: "--testPathIgnorePatterns 'cloud|legacy'", shownBy: "npx jest --testTimeout=20000 src/cloud" },
            { tests: "src/legacy/mailer.test.ts", count: 2, reason: "failsAlready", why: "It expects a year that is over.", filter: "--testPathIgnorePatterns 'cloud|legacy'", shownBy: "npx jest src/legacy/mailer.test.ts" },
          ], hints: ["Only the tests of the folders that changed are needed."] },
      }], onNo: { kind: "goTo", milestoneId: "review" }, onNoActions: [{ kind: "comment", text: "Tests are missing." }] },
      { id: "approved", title: "Approved by the team", gate: "human", approver: "Dana", teamAgentId: "pr-reviewer", onYesActions: [{ kind: "comment", text: "Approved." }] },
      { id: "merged-dev", title: "Merged to development", check: { kind: "changeReachedBranch", baseBranch: "development" } },
      { id: "delivered", title: "Mails are delivered?", teamAgentId: "environment-verifier", trials: [{ state: "failed", missing: "The mail log can only be read with a password nobody gave the Project." }, { answer: "no", kind: "pullRequest", state: "open" }], onYes: { kind: "done" }, onNo: { kind: "goTo", milestoneId: "complaints" }, onNoActions: [{ kind: "pullRequest", jobId: "repair", name: "Take it back", teamAgentId: "agent-code-fixer", instructions: "Revert it.", waits: false }] },
      { id: "complaints", title: "Complaints looked at?", teamAgentId: "environment-verifier", trials: [{ state: "off" }], onNo: { kind: "goTo", milestoneId: "delivered" } },
    ],
    changes: [{
      taskId: "task-notify-digest", title, createdAtEpochMs: now - 2 * D, at: "tests", pullRequest: { owner: "octo", repository: "notify", number: 77, headBranch: "digest", baseBranch: "development", author: "mira-k" },
      answers: {
        ci: answered("passed", "All checks passed.", now - 2 * D), small: answered("blocked", "It changes how mails are sent.", now - 2 * D + H),
        review: answered("passed", "The queue is emptied once per hour and survives a restart.", now - D), tests: answered("waiting", "The pull request has new commits that are not read yet.", now - H, { nextAttemptAtEpochMs: now + 9 * M }),
      },
      lines: on(starts, now, [["at", 2 * D, "tests"], ["notStarted"]]),
    }],
  };
}

/** A long line, and one where every answer sets several things off. */
function ledger(now: number): ProjectSpec {
  const starts = [null, "merged-dev"];
  const slack = ["mcp__claude_ai_Slack__find_user", "mcp__claude_ai_Slack__send_message"];
  const repair = { kind: "pullRequest", jobId: "repair", name: "Open a fix PR", teamAgentId: "agent-code-fixer", instructions: "Repair what this change broke on development.", waits: true } as const;
  const tell = { kind: "agent", name: "Message the developer", instructions: "Say what went wrong, with the link of the change.", recipient: "developer", tools: slack } as const;
  const pull = (number: number, headBranch: string, author: string) => ({ owner: "acme", repository: "ledger-api", number, headBranch, baseBranch: "development", author });
  const passed = (ids: readonly string[], at: number) => Object.fromEntries(ids.map((id, index) => [id, answered("passed", "Looks right.", at + index * H)]));
  const review = ["ci", "review", "tests", "security", "approved"];
  return {
    id: "proj-ledger", name: "Ledger API", folder: "/srv/termloop/repos/ledger", pipelineName: "Review and check on dev", trackedBranches: ["development"], independentLines: true,
    milestones: [
      { id: "ci", title: "CI is green", check: { kind: "pullRequestChecksPassing", baseBranch: null } },
      { id: "review", title: "PR review", teamAgentId: "pr-reviewer", fixerTeamAgentId: "agent-code-fixer", fixerJob: { jobId: "fix", name: "Fix what the review found", instructions: "Fix it." }, onNo: { kind: "stop" } },
      { id: "tests", title: "Tests cover the change?", teamAgentId: "pr-reviewer", onNo: { kind: "goTo", milestoneId: "review" }, onNoActions: [{ kind: "comment", text: "Tests are missing." }] },
      { id: "security", title: "Safe with other people's data?", teamAgentId: "pr-reviewer", onNo: { kind: "stop" } },
      { id: "approved", title: "Approved by the team", gate: "human", approver: "Dana", teamAgentId: "pr-reviewer" },
      { id: "merged-dev", title: "Merged to development", check: { kind: "changeReachedBranch", baseBranch: "development" } },
      { id: "deployed", title: "Deployed to dev?", teamAgentId: "environment-verifier", completeWhen: "The change is live on the development environment.", onNoActions: [repair, { ...tell, tools: [...slack] }] },
      {
        id: "usage", title: "Real usage without errors?", teamAgentId: "environment-verifier", completeWhen: "The logs show a call of what this change touches, and no error in those calls.", onNoActions: [repair, { ...tell, tools: [...slack] }],
        onYesActions: [{ kind: "agent", name: "Open a PR to master", instructions: "Cherry-pick this change onto master and open a pull request there. Do not merge it.", tools: [], repository: true }],
      },
    ],
    everyone: true, developers: [
      { login: "mira-k", bot: false, enabled: true, lastPullRequestAtEpochMs: now - 3 * D, contacts: [{ service: "Slack", name: "Mira Koch", source: "found" }] },
      { login: "devon", bot: false, enabled: true, lastPullRequestAtEpochMs: now - D },
    ],
    changes: [
      {
        taskId: "task-ledger-rounding", title: "Round only once per booking", createdAtEpochMs: now - 3 * D, at: "usage", pullRequest: pull(141, "rounding", "mira-k"), landings: [{ branch: "development", commit_oid: oid(41), pull_request_number: 141, landed_at_epoch_ms: now - 5 * H }],
        answers: { ...passed(review, now - 2 * D), deployed: answered("passed", "The build with this commit is live.", now - 4 * H), usage: answered("blocked", "Two of nine bookings since the deployment failed with a rounding error.", now - H) },
        actionRuns: [
          { id: "repair-141", milestoneId: "usage", milestoneTitle: "Real usage without errors?", kind: "pullRequest", answer: "no", name: "Open a fix PR", headCommit: oid(41), state: "done", waits: true, holds: true, createdAtEpochMs: now - H, finishedAtEpochMs: now - 40 * M, pullRequest: { number: 144, url: "https://github.com/acme/ledger-api/pull/144", baseBranch: "development", state: "open", shared: false } },
          { id: "tell-141", milestoneId: "usage", milestoneTitle: "Real usage without errors?", kind: "agent", answer: "no", name: "Message the developer", headCommit: oid(41), state: "done", message: "Told them about the two failed bookings.", sentTo: { login: "mira-k", name: "Mira Koch", service: "Slack" }, createdAtEpochMs: now - H, finishedAtEpochMs: now - H + M },
        ],
        lines: on(starts, now, [["done", 3 * D], ["at", 5 * H, "usage"]]),
      },
      {
        taskId: "task-ledger-close", title: "Close a month twice as fast", createdAtEpochMs: now - D, at: "tests", pullRequest: pull(146, "close-month", "devon"),
        answers: { ...passed(["ci", "review"], now - 20 * H), tests: answered("waiting", "The pull request has new commits that are not read yet.", now - H, { nextAttemptAtEpochMs: now + 9 * M }) }, lines: on(starts, now, [["at", D, "tests"], ["notStarted"]]),
      },
    ],
  };
}

export function lineProjects(now: number): readonly ProjectSpec[] {
  return [orders(now), search(now), notify(now), ledger(now)];
}
