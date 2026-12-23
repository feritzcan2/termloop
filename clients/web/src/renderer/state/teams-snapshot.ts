import type {
  DeveloperListResult,
  PlaybookDto,
  PlaybookRuntimeResult,
  ProjectDto,
  SessionDto,
  TaskDto,
  TaskSourcePullRequestCandidateDto,
  TaskSourcePullRequestDto,
  TeamAgentListResult,
} from "@termloop/contract/current";

/** Per-Task facts the dashboard needs that the generated protocol does not
    carry yet. Every field is optional so a transport that cannot supply them
    still type-checks; nothing here is invented by the views. Where a change
    has landed is not here: `TaskDto.pull_request_landings` carries it. */
export type ChangeFacts = Readonly<{
  /** The pull request's current head commit, used to tell a verdict that was
      given for an older commit. No generated DTO carries a pull request's
      head commit yet (`TaskSourcePullRequestCandidateDto` has none, and
      `reviewedHeadOid` is only what a step looked at). */
  headOid?: string;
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
  /** Whose pull requests agents work on (`developer.list`). Absent when they
      work on everyone's, or the source could not read it. */
  developers?: DeveloperListResult;
  changeFacts?: Readonly<Record<string, ChangeFacts>>;
  /** This Project's current Sessions (`session.list`), for the terminals a
      change shows. Absent when the source lists none or refused the read. */
  sessions?: readonly SessionDto[];
}>;

/** A part of the snapshot the source could not read (for example a method
    outside this device's scope). That part is left empty; the rest of the
    snapshot is still current. */
export type UnavailablePart = Readonly<{
  /** The control method that was refused. */
  method: string;
  /** The Projects it was refused for; empty when not Project-specific. */
  projectIds: readonly string[];
}>;

export type TeamsSnapshot = Readonly<{
  /** When the server produced this snapshot; durations are measured against
      the dashboard's own clock, not this. */
  observedAtEpochMs: number;
  projects: readonly TeamsProjectSnapshot[];
  /** The server's Team agents and their list revision (`teamAgent.list`).
      Absent when the source could not read them. */
  teamAgents?: TeamAgentListResult;
  unavailable?: readonly UnavailablePart[];
}>;
