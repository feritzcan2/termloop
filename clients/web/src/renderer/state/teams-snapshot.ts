import type {
  PlaybookDto,
  PlaybookRuntimeResult,
  ProjectDto,
  TaskDto,
  TaskSourcePullRequestCandidateDto,
  TaskSourcePullRequestDto,
} from "@termloop/contract/current";

/** A tracked branch a change has reached. Not on the wire yet: a parallel
    delivery adds per-Task landings. Until then the field stays optional and
    views render "not reported" when it is absent. */
export type ChangeLanding = Readonly<{
  branch: string;
  commitOid: string;
  /** The pull request that carried the change onto this branch. */
  pullRequestNumber: number | null;
  landedAtEpochMs: number;
}>;

/** Per-Task facts the dashboard needs that the generated protocol does not
    carry yet. Every field is optional so a transport that cannot supply them
    still type-checks; nothing here is invented by the views. */
export type ChangeFacts = Readonly<{
  /** The pull request's current head commit, used to tell a verdict that was
      given for an older commit. */
  headOid?: string;
  landings?: readonly ChangeLanding[];
}>;

/** Everything the dashboard reads about one Project, made only of generated
    contract DTOs (plus the optional `changeFacts` above). A daemon transport
    fills it from `project.list`, `playbook.get`, `playbook.runtime`,
    `task.list`, and the pull-request Task Source reads. */
export type TeamsProjectSnapshot = Readonly<{
  project: ProjectDto;
  playbook: PlaybookDto | null;
  runtime: PlaybookRuntimeResult | null;
  tasks: readonly TaskDto[];
  pullRequestSources: readonly TaskSourcePullRequestDto[];
  pullRequestCandidates: readonly TaskSourcePullRequestCandidateDto[];
  changeFacts?: Readonly<Record<string, ChangeFacts>>;
}>;

export type TeamsSnapshot = Readonly<{
  /** When the server produced this snapshot; durations are measured against
      the dashboard's own clock, not this. */
  observedAtEpochMs: number;
  projects: readonly TeamsProjectSnapshot[];
}>;
