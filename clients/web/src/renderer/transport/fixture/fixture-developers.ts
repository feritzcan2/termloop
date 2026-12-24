import type { DeveloperDto, DeveloperListResult } from "@termloop/contract/current";
import { loginKey } from "../../model/developer-model.js";
import type { TeamsProjectSnapshot } from "../../state/teams-snapshot.js";
import type { ChangeSpec, MilestoneSpec, ProjectSpec } from "./fixture-builders.js";
import { answered, oid, on } from "./fixture-lines.js";

/** Projects where agents work only on the pull requests of developers that
    are on: one with some on, some off and a bot, and one with everybody off. */

const M = 60_000;
const H = 60 * M;
const D = 24 * H;

/** Someone who opened a pull request. How many are open is counted. */
export type DeveloperSpec = Readonly<Omit<DeveloperDto, "openPullRequests">>;

/** The Project with `developers`: what is open and what is off follows from
    who opened it and who is on. With `everyone`, agents work for all of
    them. */
export function withDevelopers(project: TeamsProjectSnapshot, developers: readonly DeveloperSpec[], everyone = false): TeamsProjectSnapshot {
  const authorOf = new Map(project.pullRequestCandidates.map((candidate) => [candidate.taskId, loginKey(candidate.authorLogin ?? "")]));
  const enabled = new Set(developers.filter((developer) => developer.enabled).map(({ login }) => loginKey(login)));
  const open = project.tasks.filter((task) => task.status === "open");
  const listed: DeveloperListResult["developers"] = developers.map((developer) => ({
    ...developer,
    openPullRequests: open.filter((task) => authorOf.get(task.id) === loginKey(developer.login) && !task.pull_request_landings?.length && !task.pull_request_closed_unmerged).length,
  })).sort((left, right) => Number(right.enabled) - Number(left.enabled) || (right.lastPullRequestAtEpochMs ?? 0) - (left.lastPullRequestAtEpochMs ?? 0));
  if (everyone) return { ...project, developers: { projectId: project.project.id, onlyEnabled: false, developers: listed } };
  return {
    ...project,
    pullRequestSources: project.pullRequestSources.map((source) => ({ ...source, onlyEnabledDevelopers: true })),
    runtime: project.runtime && { ...project.runtime, offTaskIds: open.filter((task) => !enabled.has(authorOf.get(task.id) ?? "")).map((task) => task.id) },
    developers: { projectId: project.project.id, onlyEnabled: true, developers: listed },
  };
}

/** The Project once `login` was switched, or null for someone it does not
    know. Turned on, their open changes are checked at once. */
export function switchDeveloper(project: TeamsProjectSnapshot, login: string, enabled: boolean): TeamsProjectSnapshot | null {
  const known = project.developers?.developers ?? [];
  if (!known.some((developer) => loginKey(developer.login) === loginKey(login))) return null;
  const next = withDevelopers(project, known.map((developer) => loginKey(developer.login) === loginKey(login) ? { ...developer, enabled } : developer));
  const before = project.runtime?.offTaskIds ?? [];
  const started = before.filter((taskId) => !next.runtime?.offTaskIds?.includes(taskId));
  const checks = next.runtime?.steps.flatMap((step) => step.waitingTaskIds
    .filter((taskId) => started.includes(taskId) && !step.progress.some((progress) => progress.taskId === taskId))
    .map((taskId) => ({ routineId: step.routineId, taskId, mode: "freshEvaluator" as const, sessionId: null, sourceSessionId: null, reason: null }))) ?? [];
  return !next.runtime ? next : {
    ...next,
    runtime: { ...next.runtime, processingTaskIds: [...next.runtime.processingTaskIds, ...checks.map((check) => check.taskId)], evaluations: [...next.runtime.evaluations, ...checks] },
  };
}

/** The Project once an admin said who `login` is in a service, or that it is
    not known. */
export function setDeveloperContact(project: TeamsProjectSnapshot, login: string, service: string, name: string | null): TeamsProjectSnapshot | null {
  const list = project.developers;
  if (!list?.developers.some((developer) => loginKey(developer.login) === loginKey(login))) return null;
  return {
    ...project,
    developers: {
      ...list,
      developers: list.developers.map(({ contacts = [], ...developer }) => {
        const next = loginKey(developer.login) !== loginKey(login) ? contacts
          : [...contacts.filter((contact) => contact.service.toLowerCase() !== service.toLowerCase()), ...name === null ? [] : [{ service, name, source: "admin" as const }]];
        return next.length ? { ...developer, contacts: next } : developer;
      }),
    },
  };
}

function catalog(now: number): ProjectSpec {
  const starts = [null, "merged-main"];
  const milestones: readonly MilestoneSpec[] = [
    { id: "pr-review", title: "PR review", teamAgentId: "pr-reviewer", completeWhen: "The diff was reviewed and has no blocking problems.", onNo: { kind: "stop" } },
    { id: "tests", title: "Tests cover it?", teamAgentId: "pr-reviewer", completeWhen: "Every new path has a test." },
    { id: "merged-main", title: "Merged to main", check: { kind: "changeReachedBranch", baseBranch: "main" } },
    { id: "works", title: "Works on staging?", teamAgentId: "environment-verifier", completeWhen: "The change is live on staging and does what its pull request says." },
  ];
  const pull = (number: number, headBranch: string, author: string) => ({ owner: "acme", repository: "catalog-api", number, headBranch, baseBranch: "main", author });
  const changes: ChangeSpec[] = [
    {
      taskId: "task-catalog-sort", title: "Sort products by price", createdAtEpochMs: now - 25 * M, at: "pr-review", evaluating: true,
      pullRequest: pull(88, "sort-by-price", "Dana-K"), answers: {}, lines: on(starts, now, [["at", 25 * M, "pr-review"], ["notStarted"]]),
    },
    {
      taskId: "task-catalog-images", title: "Serve smaller product images", createdAtEpochMs: now - 2 * D, at: "pr-review",
      pullRequest: pull(84, "small-images", "devon"), lines: on(starts, now, [["stopped", 2 * D, "pr-review"], ["notStarted"]]),
      answers: { "pr-review": answered("blocked", "Images without a width are not resized and still load in full.", now - D) },
      stopped: { milestoneId: "pr-review", milestoneTitle: "PR review", reason: "stepAnsweredNo", evidence: "Images without a width are not resized and still load in full.", stoppedAtEpochMs: now - D },
    },
    {
      taskId: "task-catalog-stock", title: "Show how many items are left", createdAtEpochMs: now - 5 * D, at: "done",
      pullRequest: pull(79, "items-left", "Dana-K"), landings: [{ branch: "main", commit_oid: oid(41), pull_request_number: 79, landed_at_epoch_ms: now - 3 * D }],
      answers: { "pr-review": answered("passed", "Reads well and is covered.", now - 4 * D), tests: answered("passed", "Both new paths have a test.", now - 4 * D + H), works: answered("passed", "Staging shows the number for three products.", now - 3 * D + H) },
      lines: on(starts, now, [["done", 5 * D], ["done", 3 * D]]),
    },
    {
      taskId: "task-catalog-tags", title: "Let a shop tag its products", createdAtEpochMs: now - 3 * H, at: "pr-review",
      pullRequest: pull(87, "product-tags", "lea"), answers: {}, lines: on(starts, now, [["at", 3 * H, "pr-review"], ["notStarted"]]),
    },
    {
      taskId: "task-catalog-bulk", title: "Change many prices at once", createdAtEpochMs: now - 6 * D, at: "pr-review",
      pullRequest: pull(77, "bulk-prices", "lea"), lines: on(starts, now, [["stopped", 6 * D, "pr-review"], ["notStarted"]]),
      answers: { "pr-review": answered("blocked", "A price of zero is accepted, and nothing records who changed it.", now - 5 * D) },
      stopped: { milestoneId: "pr-review", milestoneTitle: "PR review", reason: "stepAnsweredNo", evidence: "A price of zero is accepted, and nothing records who changed it.", stoppedAtEpochMs: now - 5 * D },
    },
    {
      taskId: "task-catalog-deps", title: "Update the image library to 4.2", createdAtEpochMs: now - 9 * H, at: "pr-review",
      pullRequest: pull(86, "renovate/image-library-4.x", "renovate[bot]"), answers: {}, lines: on(starts, now, [["at", 9 * H, "pr-review"], ["notStarted"]]),
    },
  ];
  const person = (login: string, ago: number, more: Partial<DeveloperSpec> = {}): DeveloperSpec => ({ login, bot: false, enabled: false, lastPullRequestAtEpochMs: now - ago, ...more });
  return {
    id: "proj-catalog", name: "Catalog API", folder: "/srv/termloop/repos/catalog-api", pipelineName: "Main and staging", trackedBranches: ["main"], changePath: "singleBranch", independentLines: true, milestones, changes,
    developers: [
      person("Dana-K", 25 * M, { enabled: true, contacts: [{ service: "Slack", name: "Dana Kaya", source: "found" }] }), person("devon", 2 * D, { enabled: true, contacts: [{ service: "Slack", name: "Devon Reyes", source: "admin" }] }), person("lea", 3 * H), person("renovate[bot]", 9 * H, { bot: true }),
      person("mira-k", 12 * D), person("sam-o", 16 * D), person("ana-p", 21 * D), person("jo-w", 30 * D), person("kim-t", 44 * D), person("noor-b", 61 * D),
      { login: "a-contributor-with-a-really-long-login", bot: false, enabled: false },
    ],
  };
}

function mailer(now: number): ProjectSpec {
  const pull = (number: number, headBranch: string, author: string) => ({ owner: "octo", repository: "mailer", number, headBranch, baseBranch: "main", author });
  const waiting = (taskId: string, title: string, ago: number, pullRequest: ReturnType<typeof pull>): ChangeSpec => ({ taskId, title, createdAtEpochMs: now - ago, at: "pr-review", pullRequest, answers: {} });
  return {
    id: "proj-mailer", name: "Mailer", folder: "/srv/termloop/repos/mailer", pipelineName: "Main only", trackedBranches: ["main"], changePath: "singleBranch",
    milestones: [{ id: "pr-review", title: "PR review", teamAgentId: "pr-reviewer" }, { id: "merged-main", title: "Merged to main", check: { kind: "changeReachedBranch", baseBranch: "main" } }],
    changes: [
      waiting("task-mailer-retry", "Try again when a mail server is busy", 5 * H, pull(21, "retry-busy", "mira-k")),
      waiting("task-mailer-names", "Greet people by their first name", D, pull(20, "first-names", "mira-k")),
      waiting("task-mailer-footer", "Add the address to the footer", 3 * D, pull(18, "footer-address", "sam-o")),
    ],
    developers: [{ login: "mira-k", bot: false, enabled: false, lastPullRequestAtEpochMs: now - 5 * H }, { login: "sam-o", bot: false, enabled: false, lastPullRequestAtEpochMs: now - 3 * D }],
  };
}

export function developerProjects(now: number): readonly ProjectSpec[] {
  return [catalog(now), mailer(now)];
}
