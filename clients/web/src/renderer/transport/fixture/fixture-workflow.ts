import type { PlaybookCheckDto, PlaybookCheckListResult, PlaybookDto } from "@termloop/contract/current";
import { exitProblems } from "../../model/workflow-exits.js";
import { PLAYBOOK_CHANGED } from "../../state/step-agents.js";
import type { ChecksResult, WorkflowPort } from "../../state/workflow.js";

export const FIXTURE_CHECKS: readonly PlaybookCheckDto[] = [
  { id: "pr-review", name: "PR review", kind: "agent", question: "The pull request's change was reviewed at its current head commit and has no blocking defect.", builtIn: true },
  { id: "pr-merged", name: "PR is merged", kind: "deterministic", deterministicCheck: { kind: "pullRequestMerged", baseBranch: null }, builtIn: true },
  { id: "ci-green", name: "CI is green", kind: "deterministic", deterministicCheck: { kind: "pullRequestChecksPassing", baseBranch: null }, builtIn: true },
  { id: "check-notes", name: "Release note written", kind: "agent", question: "A user-visible change has a release note under docs/releases.", builtIn: false },
];

/** The Workflow page against nothing: saves apply in memory for the admin
    scenario, on the server's terms. */
export function fixtureWorkflow(admin: boolean, playbookOf: (projectId: string) => PlaybookDto | null, put: (playbook: PlaybookDto) => PlaybookDto): WorkflowPort {
  const refused = { ok: false, message: "This device can only view, so it cannot change the workflow." } as const;
  const stale = { ok: false, conflict: true, message: "Someone changed the Checks meanwhile. Nothing was saved. Look at them again." } as const;
  let checks = FIXTURE_CHECKS;
  let revision = 1;
  let next = 1;
  const list = (): ChecksResult<PlaybookCheckListResult> => ({ ok: true, value: { revision, checks: [...checks] } });
  return {
    checks: async () => list(),
    save: async (draft) => {
      if (!admin) return refused;
      const current = playbookOf(draft.projectId);
      if (current?.revision !== draft.revision) return PLAYBOOK_CHANGED;
      const refusal = exitProblems(draft.milestones)[0];
      if (refusal) return { ok: false, message: "The server refused this workflow. Nothing was saved.", refusal };
      const milestones = draft.milestones.map((step) => ({ ...step, routineId: step.routineId || `routine-${step.id}` }));
      return { ok: true, playbook: put({ ...current, ...draft, milestones }) };
    },
    saveCheck: async (_projectId, expected, draft) => {
      if (!admin) return refused;
      if (expected !== revision) return stale;
      const saved = { ...draft, id: draft.id ?? `check-added-${next++}`, builtIn: false };
      checks = checks.some((check) => check.id === saved.id) ? checks.map((check) => check.id === saved.id ? saved : check) : [...checks, saved];
      revision += 1;
      return list();
    },
    deleteCheck: async (_projectId, expected, id) => {
      if (!admin) return refused;
      if (expected !== revision) return stale;
      checks = checks.filter((check) => check.id !== id);
      revision += 1;
      return list();
    },
  };
}
