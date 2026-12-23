import type { ChangeComparisonDto, ChangeComparisonResult, TaskChangePullRequestDto } from "@termloop/contract/current";
import { FIXTURE_FIND, FIXTURE_SEND } from "./fixture-team.js";
import type { TeamsProjectSnapshot, TeamsSnapshot } from "../../state/teams-snapshot.js";
import { projectSnapshot, type MilestoneSpec, type ProjectSpec } from "./fixture-builders.js";
import { developerProjects } from "./fixture-developers.js";
import { lineProjects } from "./fixture-lines.js";
import { fixtureTeamAgents } from "./fixture-team.js";

const M = 60_000;
const H = 60 * M;
const D = 24 * H;

/** Commit ids used across the fixture; full 40-hex like the real head oids. */
const OID = {
  refundsHead: "4c1e9a7b2d3f40aa9e6b5c7d8e9f0a1b2c3d4e5f",
  webhookHead: "9a0b1c2d3e4f5061728394a5b6c7d8e9f0a1b2c3",
  ledgerHead: "0f1e2d3c4b5a69788796a5b4c3d2e1f0a9b8c7d6",
  payoutHead: "b7c6d5e4f3a2918071625344a3b2c1d0e9f8a7b6",
  payoutBlocked: "95ae202c4d6e8f0a1b3c5d7e9f1a2b4c6d8e0f12",
  feesHead: "e4d909c290d0fb1ca068ffaddf22cbd0a1b2c3d4",
  currencyOld: "3f9c2a1e5b7d40c8a1f2e3d4c5b6a7980112233a",
  currencyNew: "8b41d07c2e9f4a1b3c5d7e9f0a2b4c6d8e0f1a2b",
  ratesOld: "c0ffee1234567890abcdef1234567890abcdef12",
  ratesNew: "d15ea5e000000000000000000000000000000001",
  secretHead: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4",
  roundingHead: "5d41402abc4b2a76b9719d911017c592ae3f1b2c",
  roundingDev: "7a1b2c3d4e5f60718293a4b5c6d7e8f901234567",
  roundingMaster: "2fd4e1c67a2d28fced849ee1bb76e7391b93eb12",
  searchHead: "6f1ed002ab5595859014ebf0951522d9a1b2c3d4",
  checkoutHead: "aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d",
  checkoutDev: "1b6453892473a467d07372d45eb05abc20319311",
  heroHead: "ac3478d69a3c81fa62e60f5c3696165a4e5e6ac4",
  heroDev: "c1dfd96eea8cc2b62785275bca38ac261256e278",
  analyticsHead: "902ba3cda1883801594b6e1b452790cc53948fda",
  xssHead: "fe5dbbcea5ce7e2988b8c69bcfdfde8904aabc1f",
  pushHead: "0ade7c2cf97f75d009975f4d720d1fa6c19f4897",
  pushMain: "b1d5781111d84f7b3fe45a0852e59758cd7a87e5",
  darkHead: "17ba0791499db908433b80f37c5fbc89b870084b",
  darkMain: "7b52009b64fd0a2a49e6d8a939753077792b0554",
};

/** The admin the attribution fixtures (and `?fixture=admin`) sign in as. */
export const FIXTURE_ADMIN = { kind: "device", deviceId: "a".repeat(32), deviceName: "Ayşe Demir" } as const;

const PR_PIPELINE: readonly MilestoneSpec[] = [
  { id: "pr-review", title: "PR review", teamAgentId: "pr-reviewer", completeWhen: "The diff was reviewed and has no blocking problems." },
  { id: "merged-dev", title: "Merged to development", check: { kind: "pullRequestMerged", baseBranch: "development" } },
  { id: "verified-dev", title: "Verified on dev", teamAgentId: "environment-verifier", completeWhen: "The change behaves as described on the dev environment." },
  { id: "reached-master", title: "Reached master", check: { kind: "changeReachedBranch", baseBranch: "master" } },
  { id: "verified-prod", title: "Verified in production", gate: "human", approver: "release captain" },
];

function payments(now: number): ProjectSpec {
  const repo = { owner: "acme", repository: "payments-api" } as const;
  return {
    id: "proj-payments",
    name: "Payments API",
    folder: "/srv/termloop/repos/payments-api",
    publishResults: true,
    pipelineName: "Change to production",
    milestones: PR_PIPELINE,
    trackedBranches: ["development", "master"],
    changes: [
      {
        taskId: "task-refunds",
        title: "Add idempotency keys to refund requests",
        createdAtEpochMs: now - 38 * M,
        at: "pr-review",
        evaluating: true,
        agentAt: "pr-review",
        headOid: OID.refundsHead,
        pullRequest: { ...repo, number: 418, headBranch: "feat/refund-idempotency", baseBranch: "development", author: "mira-k" },
        answers: {},
      },
      {
        taskId: "task-webhook",
        title: "Retry webhook delivery with jitter",
        createdAtEpochMs: now - 2 * D - 3 * H,
        at: "pr-review",
        headOid: OID.webhookHead,
        pullRequest: { ...repo, number: 409, headBranch: "fix/webhook-retry-jitter", baseBranch: "development", author: "devon" },
        answers: {
          "pr-review": {
            verdict: "blocked",
            evidence: "The retry ceiling changed from 5 to 12 attempts but no test covers the new ceiling.\nThe jitter uses Math.random() without a seed, so the existing snapshot test for retry timing is now flaky (failed 2 of 5 local runs).\nA person should decide whether 12 attempts is intended before this continues.",
            decidedAtEpochMs: now - 26 * H,
            nextAttemptAtEpochMs: null,
            reviewedHeadOid: OID.webhookHead,
            waitingSinceEpochMs: now - 2 * D - 2 * H,
            pullRequestNumber: 409,
          },
        },
      },
      {
        taskId: "task-ledger",
        title: "WIP: migrate ledger amounts to decimal128",
        createdAtEpochMs: now - 5 * D,
        at: "pr-review",
        headOid: OID.ledgerHead,
        pullRequest: { ...repo, number: 377, headBranch: "spike/ledger-decimal128", baseBranch: "development", draft: true, author: "sam-o" },
        answers: {
          "pr-review": {
            verdict: "waiting",
            evidence: "The pull request is still a draft; review starts when it is marked ready.",
            decidedAtEpochMs: now - 4 * H,
            nextAttemptAtEpochMs: now + 26 * M,
            waitingOn: { kind: "pullRequest", reference: "#377 (draft)" },
            waitingSinceEpochMs: now - 5 * D,
            pullRequestNumber: 377,
          },
        },
      },
      {
        taskId: "task-currency",
        title: "Cache FX rates per request instead of per process",
        createdAtEpochMs: now - 3 * D,
        at: "pr-review",
        headOid: OID.currencyNew,
        pullRequest: { ...repo, number: 402, headBranch: "perf/fx-cache-scope", baseBranch: "development", author: "lea" },
        answers: {
          "pr-review": {
            verdict: "waiting",
            evidence: `Passed at ${OID.currencyOld.slice(0, 7)}; the pull request head is now ${OID.currencyNew.slice(0, 7)}, so this step is checked again.`,
            decidedAtEpochMs: now - 12 * M,
            nextAttemptAtEpochMs: now - 12 * M,
            waitingSinceEpochMs: now - 12 * M,
            pullRequestNumber: 402,
          },
        },
      },
      {
        taskId: "task-payout",
        title: "Expose payout schedule in the merchant API",
        createdAtEpochMs: now - 2 * D,
        at: "merged-dev",
        headOid: OID.payoutHead,
        pullRequest: { ...repo, number: 412, headBranch: "feat/payout-schedule", baseBranch: "development", author: "mira-k" },
        fixerRuns: [{
          milestoneId: "pr-review", milestoneTitle: "PR review", teamAgentId: "agent-code-fixer", teamAgentName: "Code Fixer",
          headCommit: OID.payoutBlocked, attempt: 1, startedAtEpochMs: now - 20 * H - 14 * M, finishedAtEpochMs: now - 20 * H - 9 * M,
          outcome: "pushed", pushedCommit: OID.payoutHead, commands: { ran: 2, failed: 0, lastExitCode: 0 },
          summary: "Return an empty schedule instead of an error for a merchant without payouts, and test it.",
        }],
        answers: {
          "pr-review": {
            verdict: "passed",
            evidence: "Endpoint, schema and tests reviewed. The new field is additive and documented in openapi.yaml.",
            decidedAtEpochMs: now - 20 * H,
            nextAttemptAtEpochMs: null,
            reviewedHeadOid: OID.payoutHead,
            pullRequestNumber: 412,
          },
          "merged-dev": {
            verdict: "waiting",
            evidence: "Pull request #412 is open and approved but not merged into development.",
            decidedAtEpochMs: now - 9 * M,
            nextAttemptAtEpochMs: now + 1 * M,
            waitingOn: { kind: "pullRequest", reference: "#412" },
            waitingSinceEpochMs: now - 20 * H,
            pullRequestNumber: 412,
          },
        },
      },
      {
        taskId: "task-fees",
        title: "Charge cross-border fees per transaction",
        createdAtEpochMs: now - 3 * D - 5 * H,
        at: "merged-dev",
        closedUnmerged: true,
        headOid: OID.feesHead,
        pullRequest: { ...repo, number: 405, headBranch: "feat/cross-border-fees", baseBranch: "development", author: "lea" },
        answers: {
          "pr-review": {
            verdict: "passed",
            evidence: "Fee calculation reviewed; rates come from the existing fee table.",
            decidedAtEpochMs: now - 2 * D,
            nextAttemptAtEpochMs: null,
            reviewedHeadOid: OID.feesHead,
            pullRequestNumber: 405,
          },
          "merged-dev": {
            verdict: "waiting",
            evidence: "Pull request #405 was closed without merging into development.",
            decidedAtEpochMs: now - 5 * H,
            nextAttemptAtEpochMs: null,
            waitingOn: { kind: "pullRequest", reference: "#405 (closed)" },
            waitingSinceEpochMs: now - 2 * D,
            pullRequestNumber: 405,
          },
        },
      },
      {
        taskId: "task-rates",
        title: "Round settlement totals with banker's rounding",
        createdAtEpochMs: now - 4 * D,
        at: "verified-dev",
        headOid: OID.ratesNew,
        pullRequest: { ...repo, number: 395, headBranch: "fix/settlement-rounding", baseBranch: "development", author: "devon" },
        landings: [{ branch: "development", commit_oid: OID.ratesOld, pull_request_number: 395, landed_at_epoch_ms: now - 30 * H }],
        answers: {
          "pr-review": {
            verdict: "passed",
            evidence: "Rounding change is isolated to settlement totals and covered by new property tests.",
            decidedAtEpochMs: now - 2 * D,
            nextAttemptAtEpochMs: null,
            reviewedHeadOid: OID.ratesOld,
            pullRequestNumber: 395,
          },
          "merged-dev": {
            verdict: "passed",
            evidence: "Pull request #395 merged into development.",
            decidedAtEpochMs: now - 30 * H,
            nextAttemptAtEpochMs: null,
            reviewedHeadOid: OID.ratesOld,
            pullRequestNumber: 395,
          },
          "verified-dev": {
            verdict: "waiting",
            evidence: "Waiting for the nightly settlement job on dev to produce a report with the new rounding.",
            decidedAtEpochMs: now - 2 * H,
            nextAttemptAtEpochMs: now + 4 * H,
            reviewedHeadOid: OID.ratesOld,
            waitingOn: { kind: "githubRun", reference: "nightly-settlement #2291" },
            waitingSinceEpochMs: now - 30 * H,
          },
        },
        // A hostile name and reason: both must render as plain text.
        manualMove: {
          movedBy: { kind: "device", deviceId: "b".repeat(32), deviceName: "Ravi <img src=x onerror=alert(1)>\u202E" },
          reason: "Dev report still rounds half-up.\n<script>alert(1)</script> Re-verify after the nightly job.",
          fromPassedMilestoneCount: 3,
          toPassedMilestoneCount: 2,
          movedAtEpochMs: now - 30 * H,
        },
      },
      {
        taskId: "task-secret",
        title: "Rotate the Stripe signing secret without downtime",
        createdAtEpochMs: now - 6 * D,
        at: "verified-prod",
        headOid: OID.secretHead,
        pullRequest: { ...repo, number: 381, headBranch: "ops/stripe-secret-rotation", baseBranch: "development", author: "sam-o" },
        landings: [
          { branch: "development", commit_oid: OID.secretHead, pull_request_number: 381, landed_at_epoch_ms: now - 4 * D },
          { branch: "master", commit_oid: OID.secretHead, pull_request_number: 386, landed_at_epoch_ms: now - 7 * H },
        ],
        answers: {
          "pr-review": { verdict: "passed", evidence: "Dual-secret verification window reviewed; old secret is accepted for 24h.", decidedAtEpochMs: now - 5 * D, nextAttemptAtEpochMs: null, reviewedHeadOid: OID.secretHead, pullRequestNumber: 381 },
          "merged-dev": { verdict: "passed", evidence: "Pull request #381 merged into development.", decidedAtEpochMs: now - 4 * D, nextAttemptAtEpochMs: null, reviewedHeadOid: OID.secretHead, pullRequestNumber: 381 },
          "verified-dev": { verdict: "passed", evidence: "Webhook signatures from both secrets verified on dev during the overlap window.", decidedAtEpochMs: now - 3 * D, nextAttemptAtEpochMs: null, reviewedHeadOid: OID.secretHead },
          "reached-master": { verdict: "passed", evidence: `Commit ${OID.secretHead.slice(0, 7)} is on master (release PR #386).`, decidedAtEpochMs: now - 7 * H, nextAttemptAtEpochMs: null, reviewedHeadOid: OID.secretHead, pullRequestNumber: 386 },
          "verified-prod": { verdict: "waiting", evidence: "Production rotation needs the release captain to confirm the old secret was revoked in the Stripe dashboard.", decidedAtEpochMs: now - 7 * H, nextAttemptAtEpochMs: null, waitingSinceEpochMs: now - 7 * H, waitingOn: { kind: "other", reference: "release captain sign-off" } },
        },
      },
      {
        taskId: "task-rounding",
        title: "Fix rounding in currency conversion for JPY",
        createdAtEpochMs: now - 9 * D,
        at: "done",
        headOid: OID.roundingHead,
        pullRequest: { ...repo, number: 360, headBranch: "fix/jpy-rounding", baseBranch: "development", author: "lea" },
        landings: [
          { branch: "development", commit_oid: OID.roundingDev, pull_request_number: 360, landed_at_epoch_ms: now - 8 * D },
          { branch: "master", commit_oid: OID.roundingMaster, pull_request_number: 371, landed_at_epoch_ms: now - 3 * D },
        ],
        answers: {
          "pr-review": { verdict: "passed", evidence: "JPY has zero minor units; conversion now uses the currency's exponent.", decidedAtEpochMs: now - 8 * D - 4 * H, nextAttemptAtEpochMs: null, reviewedHeadOid: OID.roundingHead, pullRequestNumber: 360 },
          "merged-dev": { verdict: "passed", evidence: "Pull request #360 merged into development.", decidedAtEpochMs: now - 8 * D, nextAttemptAtEpochMs: null, reviewedHeadOid: OID.roundingHead, pullRequestNumber: 360 },
          "verified-dev": { verdict: "passed", evidence: "Converted 10,000 JPY test charges on dev; totals match the bank file.", decidedAtEpochMs: now - 6 * D, nextAttemptAtEpochMs: null, reviewedHeadOid: OID.roundingHead },
          "reached-master": { verdict: "passed", evidence: `Commit ${OID.roundingMaster.slice(0, 7)} is on master (release PR #371).`, decidedAtEpochMs: now - 3 * D, nextAttemptAtEpochMs: null, reviewedHeadOid: OID.roundingHead, pullRequestNumber: 371 },
          "verified-prod": {
            verdict: "passed",
            evidence: "Approved by the release captain after the first production JPY settlement.",
            decidedAtEpochMs: now - 2 * D,
            nextAttemptAtEpochMs: null,
            evaluator: "user",
            decidedBy: FIXTURE_ADMIN,
            decisionReason: "First production JPY settlement reconciled with the bank file.",
          },
        },
        manualMove: {
          movedBy: FIXTURE_ADMIN,
          reason: "First production JPY settlement reconciled with the bank file.",
          fromPassedMilestoneCount: 4,
          toPassedMilestoneCount: 5,
          movedAtEpochMs: now - 2 * D,
        },
      },
    ],
  };
}

function storefront(now: number): ProjectSpec {
  const repo = { owner: "acme", repository: "storefront" } as const;
  return {
    id: "proj-storefront",
    name: "Web Storefront",
    folder: "/srv/termloop/repos/storefront",
    pipelineName: "Change to production",
    milestones: PR_PIPELINE,
    trackedBranches: ["development", "master"],
    changePath: "releasePullRequest",
    releasePullRequests: [{ number: 1215, title: "Release week 51", url: "https://github.com/acme/storefront/pull/1215", fromBranch: "development", toBranch: "master", headOid: OID.checkoutHead, draft: false, taskIds: ["task-promo", "task-checkout"], complete: false }],
    changes: [
      {
        taskId: "task-search",
        title: "Debounce product search suggestions",
        createdAtEpochMs: now - 7 * H,
        at: "pr-review",
        evaluationReason: "noEvaluatorAgent",
        headOid: OID.searchHead,
        pullRequest: { ...repo, number: 1204, headBranch: "feat/search-debounce", baseBranch: "development", author: "ana-p" },
        answers: {
          "pr-review": {
            verdict: "waiting",
            evidence: "No evaluator agent is configured on this server, so the review cannot start.",
            decidedAtEpochMs: now - 7 * H,
            nextAttemptAtEpochMs: null,
            waitingSinceEpochMs: now - 7 * H,
          },
        },
      },
      {
        taskId: "task-xss",
        title: "<img src=x onerror=alert(1)> Sanitize review widget",
        createdAtEpochMs: now - 50 * M,
        at: "pr-review",
        headOid: OID.xssHead,
        pullRequest: {
          ...repo,
          number: 1209,
          title: "<img src=x onerror=alert(1)> Sanitize review widget \u202Egnp.exe",
          url: "javascript:alert(document.cookie)",
          headBranch: "fix/<script>review-widget</script>",
          baseBranch: "development",
          author: "outside-contributor",
        },
        answers: {
          "pr-review": {
            verdict: "waiting",
            evidence: "Evaluator note: <b>not bold</b> <a href=\"javascript:alert(1)\">click</a> — this evidence is untrusted text and must render literally.",
            decidedAtEpochMs: now - 20 * M,
            nextAttemptAtEpochMs: now + 10 * M,
            waitingOn: { kind: "agentWork" },
            waitingSinceEpochMs: now - 50 * M,
          },
        },
      },
      {
        taskId: "task-analytics",
        title: "Draft: replace analytics snippet with server-side events",
        createdAtEpochMs: now - 11 * D,
        at: "pr-review",
        headOid: OID.analyticsHead,
        pullRequest: { ...repo, number: 1130, headBranch: "spike/server-events", baseBranch: "development", draft: true, author: "ana-p" },
        answers: {},
      },
      {
        taskId: "task-hero",
        title: "Lazy-load hero images below the fold",
        createdAtEpochMs: now - 3 * D,
        at: "merged-dev",
        headOid: OID.heroHead,
        pullRequest: { ...repo, number: 1188, headBranch: "perf/lazy-hero", baseBranch: "development", author: "jo" },
        answers: {
          "pr-review": { verdict: "passed", evidence: "Images below the fold use loading=lazy; LCP image keeps fetchpriority=high.", decidedAtEpochMs: now - 2 * D, nextAttemptAtEpochMs: null, reviewedHeadOid: OID.heroHead, pullRequestNumber: 1188 },
          "merged-dev": { verdict: "waiting", evidence: "Required check \"e2e (chromium)\" is still running on #1188.", decidedAtEpochMs: now - 14 * M, nextAttemptAtEpochMs: now + 6 * M, waitingOn: { kind: "githubRun", reference: "e2e (chromium) #5521" }, waitingSinceEpochMs: now - 2 * D, pullRequestNumber: 1188 },
        },
      },
      {
        taskId: "task-checkout",
        title: "Move checkout to the new cart service",
        createdAtEpochMs: now - 5 * D,
        at: "verified-dev",
        headOid: OID.checkoutHead,
        pullRequest: { ...repo, number: 1167, headBranch: "feat/cart-service-checkout", baseBranch: "development", author: "jo" },
        landings: [{ branch: "development", commit_oid: OID.checkoutDev, pull_request_number: 1167, landed_at_epoch_ms: now - 2 * D }],
        answers: {
          "pr-review": { verdict: "passed", evidence: "Checkout calls go through CartClient; feature flag cart_service_checkout gates the switch.", decidedAtEpochMs: now - 3 * D, nextAttemptAtEpochMs: null, reviewedHeadOid: OID.checkoutHead, pullRequestNumber: 1167 },
          "merged-dev": { verdict: "passed", evidence: "Pull request #1167 merged into development.", decidedAtEpochMs: now - 2 * D, nextAttemptAtEpochMs: null, reviewedHeadOid: OID.checkoutHead, pullRequestNumber: 1167 },
          "verified-dev": {
            verdict: "blocked",
            evidence: "Checkout smoke test failed twice on dev: POST /cart/checkout returned 502 from the cart service (request ids 7f3a…, 91bc…).\nThe cart service on dev appears to be down, which is outside this change.\nA person should look at the dev environment before this step is checked again.",
            decidedAtEpochMs: now - 19 * H,
            nextAttemptAtEpochMs: null,
            reviewedHeadOid: OID.checkoutHead,
            waitingSinceEpochMs: now - 2 * D,
          },
        },
      },
      {
        taskId: "task-promo",
        title: "Show promo banner countdown in the shopper's time zone",
        createdAtEpochMs: now - 6 * D,
        at: "reached-master",
        pullRequest: { ...repo, number: 1151, headBranch: "fix/promo-timezone", baseBranch: "development", author: "ana-p" },
        landings: [{ branch: "development", commit_oid: "3c59dc048e8850243be8079a5c74d079c1e8f1a2", pull_request_number: 1151, landed_at_epoch_ms: now - 4 * D }],
        answers: {
          "pr-review": { verdict: "passed", evidence: "Countdown uses Intl.DateTimeFormat with the shopper's resolved time zone.", decidedAtEpochMs: now - 5 * D, nextAttemptAtEpochMs: null, pullRequestNumber: 1151 },
          "merged-dev": { verdict: "passed", evidence: "Pull request #1151 merged into development.", decidedAtEpochMs: now - 4 * D, nextAttemptAtEpochMs: null, pullRequestNumber: 1151 },
          "verified-dev": { verdict: "passed", evidence: "Banner countdown verified on dev in Europe/Istanbul and America/Los_Angeles.", decidedAtEpochMs: now - 3 * D, nextAttemptAtEpochMs: null },
          "reached-master": { verdict: "waiting", evidence: "Waiting for the weekly release PR from development to master.", decidedAtEpochMs: now - 40 * M, nextAttemptAtEpochMs: now + 20 * M, waitingOn: { kind: "pullRequest", reference: "release PR development → master" }, waitingSinceEpochMs: now - 3 * D },
        },
      },
      {
        taskId: "task-old-closed",
        title: "Remove legacy coupon endpoint",
        createdAtEpochMs: now - 20 * D,
        at: "done",
        closed: true,
        pullRequest: { ...repo, number: 1040, headBranch: "chore/remove-coupons-v1", baseBranch: "development", author: "jo" },
        answers: {
          "pr-review": { verdict: "passed", evidence: "No callers remain.", decidedAtEpochMs: now - 19 * D, nextAttemptAtEpochMs: null, pullRequestNumber: 1040 },
        },
      },
    ],
  };
}

function mobile(now: number): ProjectSpec {
  const repo = { owner: "acme", repository: "mobile-app" } as const;
  return {
    id: "proj-mobile",
    name: "Mobile App",
    folder: "/srv/termloop/repos/mobile-app",
    pipelineName: "Change to TestFlight",
    milestones: [
      { id: "pr-review", title: "PR review", teamAgentId: "pr-reviewer", fixerTeamAgentId: "agent-code-fixer", onNo: { kind: "stop" }, onNoActions: [{ kind: "comment", text: "{{step}} answered {{answer}}. @acme/mobile, please take a look." }] },
      { id: "merged-main", title: "Merged to main", check: { kind: "pullRequestMerged", baseBranch: "main" }, onYesActions: [{ kind: "comment", text: "On its way to TestFlight." }, { kind: "agent", jobId: "tell-dana", name: "Tell Dana in Chat", instructions: "Write Dana Kaya in Chat that the change reached main. Name the ticket or the pull request, and add its link.", tools: [FIXTURE_FIND, FIXTURE_SEND] }] },
      { id: "testflight", title: "Shipped to TestFlight", completeWhen: "A TestFlight build containing the change is processed.", onNo: { kind: "goTo", milestoneId: "pr-review" } },
    ],
    trackedBranches: ["main"],
    changePath: "singleBranch",
    sourceState: "attention",
    sourceFailure: "rateLimited",
    changes: [
      {
        taskId: "task-push",
        title: "Deep-link push notifications to the order screen",
        createdAtEpochMs: now - 4 * D,
        at: "testflight",
        headOid: OID.pushHead,
        pullRequest: { ...repo, number: 233, headBranch: "feat/push-deeplink", baseBranch: "main", author: "kai" },
        landings: [{ branch: "main", commit_oid: OID.pushMain, pull_request_number: 233, landed_at_epoch_ms: now - 2 * D }],
        actionRuns: [
          { milestoneId: "merged-main", milestoneTitle: "Merged to main", kind: "comment", answer: "yes", headCommit: OID.pushHead, state: "failed", reason: "githubAppNotInstalled", createdAtEpochMs: now - 2 * D, finishedAtEpochMs: now - D },
          { id: "act-push", name: "Tell Dana in Chat", milestoneId: "merged-main", milestoneTitle: "Merged to main", kind: "agent", answer: "yes", headCommit: OID.pushHead, state: "unclear", reason: "timedOut", createdAtEpochMs: now - 2 * D, finishedAtEpochMs: now - 2 * D + 4 * M },
        ],
        answers: {
          "pr-review": { verdict: "passed", evidence: "Route parsing covered by unit tests; unknown routes fall back to Home.", decidedAtEpochMs: now - 3 * D, nextAttemptAtEpochMs: null, reviewedHeadOid: OID.pushHead, pullRequestNumber: 233 },
          "merged-main": { verdict: "passed", evidence: "Pull request #233 merged into main.", decidedAtEpochMs: now - 2 * D, nextAttemptAtEpochMs: null, reviewedHeadOid: OID.pushHead, pullRequestNumber: 233 },
          "testflight": {
            verdict: "waiting",
            evidence: "The App Store Connect connector is not available on this server, so the build list cannot be read.",
            decidedAtEpochMs: now - 30 * M,
            nextAttemptAtEpochMs: now + 30 * M,
            waitingOn: { kind: "connector", reference: "App Store Connect" },
            waitingSinceEpochMs: now - 2 * D,
          },
        },
      },
      {
        taskId: "task-dark",
        title: "Respect the system dark mode on Android 15",
        createdAtEpochMs: now - 8 * D,
        at: "done",
        headOid: OID.darkHead,
        pullRequest: { ...repo, number: 219, headBranch: "fix/android-dark-mode", baseBranch: "main", author: "kai" },
        landings: [{ branch: "main", commit_oid: OID.darkMain, pull_request_number: 219, landed_at_epoch_ms: now - 6 * D }],
        actionRuns: [
          { id: "act-dark", name: "Tell Dana in Chat", milestoneId: "merged-main", milestoneTitle: "Merged to main", kind: "agent", answer: "yes", headCommit: OID.darkHead, state: "done", message: "Wrote Dana Kaya a direct message with the link to #219.", createdAtEpochMs: now - 6 * D, finishedAtEpochMs: now - 6 * D + M },
        ],
        answers: {
          "pr-review": { verdict: "passed", evidence: "Theme now reads Configuration.UI_MODE_NIGHT_MASK at startup and on change.", decidedAtEpochMs: now - 7 * D, nextAttemptAtEpochMs: null, reviewedHeadOid: OID.darkHead, pullRequestNumber: 219 },
          "merged-main": { verdict: "passed", evidence: "Pull request #219 merged into main.", decidedAtEpochMs: now - 6 * D, nextAttemptAtEpochMs: null, reviewedHeadOid: OID.darkHead, pullRequestNumber: 219 },
          "testflight": { verdict: "passed", evidence: `TestFlight build 2.14.0 (412) contains ${OID.darkMain.slice(0, 7)}.`, decidedAtEpochMs: now - 5 * D, nextAttemptAtEpochMs: null },
        },
      },
      {
        taskId: "task-locale",
        title: "Format prices with the device locale",
        createdAtEpochMs: now - 2 * D,
        at: "stopped",
        pullRequest: { ...repo, number: 238, headBranch: "feat/locale-prices", baseBranch: "main", author: "lin" },
        answers: {
          "pr-review": { verdict: "blocked", evidence: "Prices in <b>tr-TR</b> still show a decimal point.", decidedAtEpochMs: now - 5 * H, nextAttemptAtEpochMs: null, pullRequestNumber: 238 },
        },
        actionRuns: [
          { milestoneId: "pr-review", milestoneTitle: "PR review", kind: "comment", answer: "no", headCommit: OID.xssHead, state: "done", createdAtEpochMs: now - 5 * H, finishedAtEpochMs: now - 5 * H + M, commentId: 1_001 },
        ],
        stopped: { milestoneId: "pr-review", milestoneTitle: "PR review", reason: "stepAnsweredNo", evidence: "Prices in <b>tr-TR</b> still show a decimal point.", stoppedAtEpochMs: now - 5 * H },
        route: { path: ["pr-review"], stepEntries: [], lastExit: { milestoneId: "pr-review", milestoneTitle: "PR review", answer: "no", to: "stopped", stopReason: "stepAnsweredNo", takenAtEpochMs: now - 5 * H } },
      },
      {
        taskId: "task-offline",
        title: "Queue order edits while offline",
        createdAtEpochMs: now - 3 * M,
        at: "unplaced",
        pullRequest: { ...repo, number: 241, headBranch: "feat/offline-order-edits", baseBranch: "main", author: "lin" },
        answers: {},
      },
    ],
  };
}

function infrastructure(): ProjectSpec {
  return {
    id: "proj-infra",
    name: "Infrastructure",
    folder: "/srv/termloop/repos/infra",
    pipelineName: "Change to production",
    milestones: [
      { id: "plan-review", title: "Plan review" },
      { id: "applied", title: "Applied", gate: "human", approver: "on-call SRE" },
    ],
    trackedBranches: ["main"],
    changes: [],
  };
}

/** Every change reaches master in a second pull request of its own. */
function billing(now: number): ProjectSpec {
  const repo = { owner: "acme", repository: "billing", baseBranch: "development" } as const;
  const passed = (evidence: string) => ({ verdict: "passed" as const, evidence, decidedAtEpochMs: now - 2 * D, nextAttemptAtEpochMs: null });
  const merged = { "code-review": passed("Reviewed."), "in-dev": passed("Merged into development.") };
  const landed = (number: number) => [{ branch: "development", commit_oid: OID.ratesOld, pull_request_number: number, landed_at_epoch_ms: now - 2 * D }];
  const onDev = { ...merged, "works-dev": passed("Works.") };
  const second = (number: number, more: Partial<TaskChangePullRequestDto> & Pick<TaskChangePullRequestDto, "matched_by">): TaskChangePullRequestDto => ({
    number, url: `https://github.com/acme/billing/pull/${number}`, target_branch: "master", state: "open", head_oid: OID.ratesNew, proven: false, ...more,
  });
  const compared = (result: ChangeComparisonResult, evidence: string): ChangeComparisonDto => ({ result, evidence, first_head_oid: OID.ratesOld, second_head_oid: OID.ratesNew, compared_at_epoch_ms: now - H });
  return {
    id: "proj-billing",
    name: "Billing",
    folder: "/srv/termloop/repos/billing",
    pipelineName: "Change to production",
    trackedBranches: ["development", "master"],
    milestones: [
      { id: "code-review", title: "Is the code good?", teamAgentId: "pr-reviewer", fixerTeamAgentId: "agent-code-fixer", completeWhen: "The diff was reviewed and has no blocking problems." },
      { id: "in-dev", title: "Merged to development", check: { kind: "changeReachedBranch", baseBranch: "development" } },
      { id: "works-dev", title: "Works on the dev site?", teamAgentId: "environment-verifier", onNo: { kind: "stop" }, completeWhen: "The change behaves as described on the dev site." },
      { id: "in-master", title: "Merged to master", check: { kind: "changeReachedBranch", baseBranch: "master" } },
      { id: "works-live", title: "Works on the live site?", teamAgentId: "environment-verifier", onNo: { kind: "stop" }, completeWhen: "The change behaves as described on the live site." },
    ],
    changePath: "pullRequestPerChange",
    unmatchedPullRequests: [{ number: 340, headOid: OID.ratesNew, reason: "severalTasks", taskIds: ["task-discount", "task-retry"] }],
    changes: [
      { taskId: "task-dunning", title: "Remind customers before a card expires", createdAtEpochMs: now - 40 * M, at: "code-review", evaluating: true, pullRequest: { ...repo, number: 331, headBranch: "feat/PAY-91-card-expiry", author: "mira-k" }, answers: {} },
      {
        taskId: "task-invoice", title: "Number invoices per country", createdAtEpochMs: now - 5 * H, at: "code-review", pullRequest: { ...repo, number: 327, headBranch: "feat/PAY-88-invoice-numbers", author: "devon" },
        answers: { "code-review": { verdict: "blocked", evidence: "Two countries share one counter.", decidedAtEpochMs: now - 20 * M, nextAttemptAtEpochMs: null } },
        fixerRuns: [{ milestoneId: "code-review", milestoneTitle: "Is the code good?", teamAgentId: "agent-code-fixer", teamAgentName: "Code Fixer", headCommit: OID.feesHead, attempt: 2, startedAtEpochMs: now - 4 * M, outcome: "inProgress" }],
      },
      { taskId: "task-both", title: "Receipt discount and charge retry", createdAtEpochMs: now - 30 * M, at: "code-review", pullRequest: { ...repo, number: 340, headBranch: "release/two-fixes", baseBranch: "master", author: "lea" }, answers: {} },
      { taskId: "task-discount", title: "Show the discount on the receipt", createdAtEpochMs: now - D, at: "in-dev", pullRequest: { ...repo, number: 322, headBranch: "feat/PAY-86-receipt-discount", author: "lea" }, answers: { "code-review": passed("Reviewed.") } },
      {
        taskId: "task-retry", title: "Retry a failed charge once a day", createdAtEpochMs: now - 3 * D, at: "works-dev", landings: landed(320), pullRequest: { ...repo, number: 320, headBranch: "fix/PAY-85-charge-retry", author: "sam-o" },
        answers: { ...merged, "works-dev": { verdict: "waiting", evidence: "The deploy to the dev site still runs.", decidedAtEpochMs: now - 4 * M, nextAttemptAtEpochMs: now + 6 * M } },
      },
      {
        taskId: "task-credit", title: "Price credits like invoices", createdAtEpochMs: now - 4 * D, at: "in-master", landings: landed(312), pullRequest: { ...repo, number: 312, headBranch: "feat/PAY-79-credit-prices", author: "devon" },
        later: [second(318, { matched_by: "ticket", comparison: compared("missing", "PriceService is the same. Its test CreditPriceTest is missing in the second pull request.") })],
        answers: { ...onDev, "in-master": { verdict: "blocked", evidence: "PR #318 does not bring all of PR #312 to master.", decidedAtEpochMs: now - H, nextAttemptAtEpochMs: null } },
      },
      {
        taskId: "task-iban", title: "Check the IBAN before saving it", createdAtEpochMs: now - 5 * D, at: "in-master", landings: landed(309), pullRequest: { ...repo, number: 309, headBranch: "fix/PAY-77-iban", author: "sam-o" },
        later: [second(317, { state: "merged", matched_by: "trailer", comparison: compared("unclear", "The second one also moves the validation to another module. Whether the old callers still use it could not be established.") })],
        answers: { ...onDev, "in-master": { verdict: "blocked", evidence: "A person has to decide whether PR #317 brings PR #309 to master.", decidedAtEpochMs: now - 2 * H, nextAttemptAtEpochMs: null } },
      },
      {
        taskId: "task-reminder", title: "Send payment reminders in the morning", createdAtEpochMs: now - 6 * D, at: "in-master", landings: landed(303), pullRequest: { ...repo, number: 303, headBranch: "feat/PAY-72-reminders", author: "mira-k" },
        later: [second(314, { state: "merged", matched_by: "trailer", proven: true, reverted_by_number: 329 })],
        answers: { ...onDev, "in-master": { verdict: "waiting", evidence: "PR #314 brought the change of PR #303 to master, and PR #329 took it back.", decidedAtEpochMs: now - 3 * H, nextAttemptAtEpochMs: now + 9 * M } },
      },
      {
        taskId: "task-vat", title: "Send the VAT number to the ledger", createdAtEpochMs: now - 6 * D, at: "in-master", landings: landed(305), pullRequest: { ...repo, number: 305, headBranch: "feat/PAY-74-vat-ledger", author: "lea" },
        later: [second(316, { matched_by: "sameCode", proven: true })],
        answers: { ...onDev, "in-master": { verdict: "waiting", evidence: "PR #316 brings the change of PR #305 to master and is not merged yet.", decidedAtEpochMs: now - 5 * M, nextAttemptAtEpochMs: now + 5 * M } },
      },
      {
        taskId: "task-export", title: "Export payments as CSV", createdAtEpochMs: now - 8 * D, at: "works-live", landings: [...landed(301), { branch: "master", commit_oid: OID.roundingMaster, pull_request_number: 310, landed_at_epoch_ms: now - D }], pullRequest: { ...repo, number: 301, headBranch: "feat/PAY-70-export", author: "ana-p" },
        later: [second(310, { state: "merged", matched_by: "ticket", proven: true, comparison: compared("same", "Both add the same export. Only the import list differs, because master has no currency module yet.") })],
        answers: { ...onDev, "in-master": passed("The change of PR #301 reached master as 2fd4e1c with PR #310.") }, evaluating: true,
      },
    ],
  };
}

const CHECKOUT_WORK = [
  "Keep the basket after signing in", "Show delivery dates per item", "Accept vouchers with a space in them", "Charge the deposit only once", "Explain a declined card",
  "Validate house numbers", "Load saved addresses faster", "Round tax per line", "Remember the chosen currency", "Send the receipt again on request",
] as const;

/** Most changes wait for a person at the first of three steps, and someone is
    told once a change is merged. */
function checkout(now: number): ProjectSpec {
  return {
    id: "proj-checkout",
    name: "Checkout API",
    folder: "/srv/termloop/repos/checkout-api",
    pipelineName: "Change to production",
    trackedBranches: ["development", "master"],
    changePath: "pullRequestPerChange",
    milestones: [
      { id: "pr-review", title: "PR review", teamAgentId: "pr-reviewer", completeWhen: "The diff was reviewed and has no blocking problems." },
      {
        id: "merged-dev", title: "Merged to development", check: { kind: "changeReachedBranch", baseBranch: "development" },
        onYesActions: [{ kind: "agent", jobId: "tell-dana", name: "Tell Dana in Chat", instructions: "Find Dana Kaya in Chat and send one direct message: the change reached development. Name its ticket and add the link of the pull request. Write to nobody else.", tools: [FIXTURE_FIND, FIXTURE_SEND] }],
      },
      { id: "merged-master", title: "Merged to master", check: { kind: "changeReachedBranch", baseBranch: "master" } },
    ],
    changes: Array.from({ length: 30 }, (_, index) => ({
      taskId: `task-checkout-${index}`, title: `${CHECKOUT_WORK[index % CHECKOUT_WORK.length]!}${index < CHECKOUT_WORK.length ? "" : `, part ${Math.floor(index / CHECKOUT_WORK.length) + 1}`}`,
      createdAtEpochMs: index ? now - 14 * D - index * 3 * H : now - 2 * H, at: "pr-review",
      pullRequest: { owner: "acme", repository: "checkout-api", number: 540 - index, headBranch: `feat/PAY-${140 - index}-checkout`, baseBranch: "development", author: ["mira-k", "devon", "lea"][index % 3]! },
      ...(index ? { answers: { "pr-review": { verdict: "blocked" as const, evidence: "A blocking problem is left in the diff.", decidedAtEpochMs: now - 12 * D - index * H, nextAttemptAtEpochMs: null, pullRequestNumber: 540 - index } } } : { evaluating: true, answers: {} }),
    })),
  };
}

/** The demo dataset, with every time relative to `now` so durations stay
    realistic whenever the fixture is opened. */
export function demoSnapshot(now: number): TeamsSnapshot {
  const projects = [payments(now), storefront(now), mobile(now), infrastructure(), billing(now), checkout(now), ...lineProjects(now), ...developerProjects(now)].map((spec) => projectSnapshot(spec, now));
  return { observedAtEpochMs: now, projects, teamAgents: fixtureTeamAgents(projects) };
}

export function emptySnapshot(now: number): TeamsSnapshot {
  return { observedAtEpochMs: now, projects: [], teamAgents: fixtureTeamAgents([]) };
}

/** One scripted update: the evaluating refunds change passes review and moves
    to "Merged to development", to show live movement on the board. */
export function demoAdvance(now: number, startedAt: number): TeamsProjectSnapshot {
  const spec = payments(startedAt);
  const changes = spec.changes.map((change) => change.taskId !== "task-refunds" ? change : {
    ...change,
    evaluating: false,
    at: "merged-dev",
    answers: {
      "pr-review": { verdict: "passed" as const, evidence: "Idempotency key is stored with a unique index; replayed refunds return the original result.", decidedAtEpochMs: now, nextAttemptAtEpochMs: null, reviewedHeadOid: OID.refundsHead, pullRequestNumber: 418 },
      "merged-dev": { verdict: "waiting" as const, evidence: "Pull request #418 is approved but not merged into development.", decidedAtEpochMs: now, nextAttemptAtEpochMs: now + 2 * M, waitingOn: { kind: "pullRequest" as const, reference: "#418" }, waitingSinceEpochMs: now, pullRequestNumber: 418 },
    },
  });
  return projectSnapshot({ ...spec, changes }, startedAt);
}
