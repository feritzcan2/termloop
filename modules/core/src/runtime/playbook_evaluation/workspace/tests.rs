use std::path::PathBuf;
use std::sync::Mutex;
use termloop_observability::ContainerRunKind;

use super::*;
use crate::companion_integrations::playbook_runtime::StewardStepVerdict;
use crate::companion_integrations::playbook_runtime::tests::{
    HEAD_A, HEAD_B, import_pull_request_task, pipeline_runtime_with_steward,
    refresh_pull_request_seven,
};
use crate::session_launch::PlaybookEvaluationLaunch;
use termloop_domain::{
    PlaybookDeterministicCheckKind, PlaybookEvaluationOutcome, PlaybookStepProgress,
};

/// What the fake read as the repository's own rules.
pub(crate) const FAKE_RULES: &str = "Payments API: amounts are integers.";

/// Hands out the Project folder's sibling directory instead of running Git.
pub(crate) struct FakeWorkspaces {
    directory: PathBuf,
    pub(crate) failure: Mutex<Option<EvaluationWorkspaceFailure>>,
    released: Mutex<Vec<String>>,
}

impl EvaluationWorkspaceProvider for FakeWorkspaces {
    fn prepare(
        &self,
        request: &EvaluationWorkspaceRequest,
    ) -> Result<EvaluationWorkspace, EvaluationWorkspaceFailure> {
        if let Some(failure) = *self.failure.lock().unwrap() {
            return Err(failure);
        }
        let commit = match &request.commit {
            EvaluationCommit::PullRequestHead { head } => head.clone(),
            EvaluationCommit::Landed { commit, .. } => commit.clone(),
            EvaluationCommit::Comparison { pair, .. } => Some(pair.second_head_oid.clone()),
        };
        let directory = self.directory.join(request.slot.to_string());
        std::fs::create_dir_all(&directory).unwrap();
        Ok(EvaluationWorkspace {
            directory: directory.to_str().unwrap().to_owned(),
            commit: commit.unwrap_or_else(|| HEAD_A.to_owned()),
            base_commit: None,
            compared_base_commit: None,
            rules_commit: None,
        })
    }

    fn repository_rules(
        &self,
        _: &std::path::Path,
        workspace: &EvaluationWorkspace,
    ) -> termloop_invocation::RepositoryRules {
        termloop_invocation::RepositoryRules::Read {
            commit: workspace.commit.clone(),
            files: vec![termloop_invocation::RepositoryRuleFile {
                paths: vec!["CLAUDE.md".into()],
                text: FAKE_RULES.into(),
            }],
            left_out: vec![],
            more: false,
        }
    }

    fn release(&self, run_id: &str) {
        self.released.lock().unwrap().push(run_id.to_owned());
    }
}

pub(crate) fn install_fake(
    runtime: &mut CoreRuntime,
    claim: &StewardRoutineClaim,
) -> Arc<FakeWorkspaces> {
    install_fake_for(runtime, &claim.capability.as_ref().unwrap().project_id)
}

pub(crate) fn install_fake_for(runtime: &mut CoreRuntime, project_id: &str) -> Arc<FakeWorkspaces> {
    let folder = runtime
        .store
        .projects()
        .iter()
        .find(|project| project.id == *project_id)
        .unwrap()
        .folder_path
        .clone();
    let fake = Arc::new(FakeWorkspaces {
        directory: PathBuf::from(folder).join("evaluation-pool"),
        failure: Mutex::new(None),
        released: Mutex::new(vec![]),
    });
    runtime.configure_evaluation_workspaces(fake.clone());
    fake
}

pub(crate) fn leased_container(
    runtime: &CoreRuntime,
    run_id: &str,
) -> Arc<termloop_teams_containers::RunContainer> {
    let leases = &runtime.playbook_evaluation.workspaces.leases;
    leases[run_id].container.clone().unwrap()
}

/// As after a restart of the server.
pub(crate) fn forget_leases(runtime: &mut CoreRuntime) {
    runtime.playbook_evaluation.workspaces.leases.clear();
}

/// Ends the workspaces of earlier checks, whose agents never ran here.
pub(crate) fn free_workspaces(runtime: &mut CoreRuntime) {
    for lease in runtime.playbook_evaluation.workspaces.leases.values_mut() {
        lease.session_id = None;
    }
    runtime.release_ended_evaluation_workspaces();
}

/// Leases a workspace for `claim` without Git, ready the moment the step was
/// claimed, as the server does before it plans the evaluator.
pub(crate) fn lease_for_test(runtime: &mut CoreRuntime, claim: &StewardRoutineClaim) -> PathBuf {
    if runtime.playbook_evaluation.workspaces.provider.is_none() {
        install_fake(runtime, claim);
    }
    let prepared = prepare(runtime, claim);
    let directory = PathBuf::from(&prepared.as_ref().unwrap().workspace.directory);
    assert!(
        runtime
            .settle_evaluation_workspace(claim, prepared)
            .unwrap()
            .is_none()
    );
    let capability = claim.capability.as_ref().unwrap();
    runtime
        .playbook_evaluation
        .workspaces
        .leases
        .get_mut(&capability.check_id)
        .unwrap()
        .prepared
        .as_mut()
        .unwrap()
        .1 = capability.claimed_at_epoch_ms;
    directory
}

pub(crate) fn prepare(
    runtime: &mut CoreRuntime,
    claim: &StewardRoutineClaim,
) -> Result<PreparedEvaluation, EvaluationWorkspaceFailure> {
    match runtime.lease_evaluation_workspace(claim).unwrap() {
        EvaluationWorkspaceStep::Prepare(plan) => plan.prepare(),
        EvaluationWorkspaceStep::NotNeeded => panic!("an unattended evaluator needs a workspace"),
        EvaluationWorkspaceStep::Answered(result) => panic!("no workspace was leased: {result}"),
    }
}

/// A Teams Project with pull request 7 imported at `HEAD_A` and Claude as
/// its evaluator agent.
fn teams_runtime() -> (CoreRuntime, PathBuf, String) {
    let (mut runtime, root, project) = pipeline_runtime_with_steward(false);
    runtime.configure_agent_observations(crate::test_agent_observation_transport(root.clone()));
    import_pull_request_task(&mut runtime, &root, &project, Some(HEAD_A));
    name_evaluator_agent(&mut runtime, &project, "claude");
    (runtime, root, project)
}

pub(crate) fn name_evaluator_agent(runtime: &mut CoreRuntime, project: &str, agent_id: &str) {
    let revision = runtime.state_revision();
    runtime
        .store
        .set_project_task_automation_configuration(
            &runtime.write_authority,
            termloop_domain::ProjectTaskAutomationConfiguration {
                project_id: project.to_owned(),
                create_worktree: true,
                worktree_prefix: "termloop".into(),
                base_ref: None,
                agent_id: Some(agent_id.into()),
                workflow_id: None,
                model: Some("sonnet".into()),
                permission: Some("acceptEdits".into()),
                reasoning: Some("high".into()),
                kickoff_message: None,
            },
            revision,
        )
        .unwrap();
}

pub(crate) fn claim(
    runtime: &mut CoreRuntime,
    project: &str,
    check_id: &str,
) -> StewardRoutineClaim {
    runtime
        .claim_next_playbook_step_or_idle(
            project,
            check_id.into(),
            termloop_platform::current_epoch_ms(),
        )
        .unwrap()
}

fn start(runtime: &mut CoreRuntime, claim: &StewardRoutineClaim) -> String {
    lease_for_test(runtime, claim);
    let PlaybookEvaluationLaunch::Fresh { check_id, .. } =
        runtime.plan_playbook_evaluation(claim).unwrap()
    else {
        panic!("an unattended evaluator starts in its workspace");
    };
    check_id
}

fn move_head(runtime: &mut CoreRuntime, root: &std::path::Path) {
    let now = termloop_platform::current_epoch_ms();
    refresh_pull_request_seven(runtime, root, Some(HEAD_B), 2_000, now);
}

/// Other runs of this Project holding `count` workspaces.
fn occupy(runtime: &mut CoreRuntime, project: &str, count: usize) {
    for (index, slot) in EVALUATION_SLOTS.into_iter().take(count).enumerate() {
        runtime.playbook_evaluation.workspaces.leases.insert(
            format!("other-{index}"),
            Lease {
                project_id: project.to_owned(),
                slot,
                commit: EvaluationCommit::PullRequestHead { head: None },
                // Still being prepared: only its own preparer ends it.
                prepared: None,
                session_id: None,
                run: None,
                kind: ContainerRunKind::Run,
                ended_as: None,
                cache: None,
                container: None,
                ending: false,
                commands: PlaybookRunCommands::default(),
                used_for: LeaseUse::default(),
            },
        );
    }
}

/// Runs of other Projects holding `count` containers.
impl CoreRuntime {
    pub(crate) fn free_all_workspaces(&mut self) {
        self.playbook_evaluation.workspaces.leases.clear();
    }
}

pub(crate) fn occupy_with_containers(
    runtime: &mut CoreRuntime,
    count: usize,
    environment: &ProjectRunEnvironment,
) {
    for index in 0..count {
        runtime.playbook_evaluation.workspaces.leases.insert(
            format!("run-{index}"),
            Lease {
                project_id: format!("project-{index}"),
                slot: 0,
                commit: EvaluationCommit::PullRequestHead { head: None },
                prepared: None,
                session_id: None,
                run: Some(environment.clone()),
                kind: ContainerRunKind::Run,
                ended_as: None,
                cache: None,
                container: None,
                ending: false,
                commands: PlaybookRunCommands::default(),
                used_for: LeaseUse::default(),
            },
        );
    }
}

fn answer(runtime: &CoreRuntime) -> Option<PlaybookStepProgress> {
    let task_id = runtime
        .store
        .issue_links()
        .iter()
        .find(|link| link.provider == IssueLinkProvider::PullRequest)
        .map(|link| link.task_id.clone())
        .unwrap();
    runtime
        .store
        .playbook_step_progress()
        .iter()
        .find(|answer| answer.task_id == task_id)
        .cloned()
}

#[test]
fn a_full_pool_makes_the_step_wait_and_a_release_starts_it() {
    let (mut runtime, root, project) = teams_runtime();
    let first = claim(&mut runtime, &project, "first");
    install_fake(&mut runtime, &first);
    // Another Project's leases do not count.
    occupy(&mut runtime, "another-project", 2);
    runtime.playbook_evaluation.workspaces.leases.clear();
    occupy(&mut runtime, &project, EVALUATION_WORKSPACES_PER_PROJECT);
    let EvaluationWorkspaceStep::Answered(result) =
        runtime.lease_evaluation_workspace(&first).unwrap()
    else {
        panic!("no workspace is free");
    };
    assert_eq!(result["evaluation"]["reason"], NO_FREE_WORKSPACE);
    // It holds no claim while it waits and is not asked again on its own.
    assert!(claim(&mut runtime, &project, "spin").capability.is_none());
    assert!(!runtime.release_ended_evaluation_workspaces());
    assert!(claim(&mut runtime, &project, "spin").capability.is_none());

    runtime.end_evaluation_workspace_lease("other-1");
    let next = claim(&mut runtime, &project, "next");
    assert!(next.capability.is_some());
    assert_eq!(start(&mut runtime, &next), "next");
    assert_eq!(
        runtime.playbook_evaluation.workspaces.leases["next"].slot,
        1
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn no_evaluator_ever_gets_the_place_a_request_keeps() {
    let mut slots = workspace_slots().collect::<Vec<_>>();
    slots.sort_unstable();
    // Each once, and none left out: every folder there is has an owner.
    assert_eq!(slots, [0, 1, 2, 3, 4, 5, 6]);
    // Stored requests name these.
    assert_eq!(REQUEST_WORKSPACES, 2..4);
}

#[test]
fn another_projects_leases_leave_this_pool_free() {
    let (mut runtime, root, project) = teams_runtime();
    let first = claim(&mut runtime, &project, "first");
    occupy(&mut runtime, "another-project", 2);
    start(&mut runtime, &first);
    assert_eq!(
        runtime.playbook_evaluation.workspaces.leases["first"].slot,
        0
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn every_way_a_run_ends_releases_its_workspace() {
    type End = fn(&mut CoreRuntime, &str);
    let ends: [(&str, End); 4] = [
        ("launch failure", |runtime, check_id| {
            runtime.fail_playbook_evaluation_launch(check_id).unwrap();
        }),
        ("start bound or timeout", |runtime, check_id| {
            let evaluation = runtime
                .playbook_evaluation
                .evaluations
                .get_mut(check_id)
                .unwrap();
            evaluation.could_start_at_epoch_ms = 0;
            runtime.obsolete_playbook_evaluator_sessions().unwrap();
        }),
        ("cancelled check", |runtime, check_id| {
            let capability = runtime.playbook_evaluation.evaluations[check_id]
                .capability
                .clone();
            assert!(runtime.release_steward_routine_claim(&capability));
            runtime.obsolete_playbook_evaluator_sessions().unwrap();
        }),
        ("verdict", |runtime, check_id| {
            let evaluation = runtime.playbook_evaluation.evaluations[check_id].clone();
            runtime
                .apply_playbook_step_verdicts(
                    &evaluation.capability,
                    vec![StewardStepVerdict {
                        task_id: evaluation.task_id.clone(),
                        verdict: PlaybookStepVerdict::Passed,
                        evidence: "Read the change.".into(),
                        due_in_seconds: None,
                        waiting_on: None,
                    }],
                    "report".into(),
                    termloop_platform::current_epoch_ms(),
                )
                .unwrap();
            runtime.obsolete_playbook_evaluator_sessions().unwrap();
        }),
    ];
    for (name, end) in ends {
        let (mut runtime, root, project) = teams_runtime();
        let first = claim(&mut runtime, &project, "first");
        let fake = install_fake(&mut runtime, &first);
        let check_id = start(&mut runtime, &first);
        assert!(!runtime.release_ended_evaluation_workspaces(), "{name}");
        end(&mut runtime, &check_id);
        assert!(runtime.release_ended_evaluation_workspaces(), "{name}");
        assert!(
            runtime.playbook_evaluation.workspaces.leases.is_empty(),
            "{name}"
        );
        assert_eq!(*fake.released.lock().unwrap(), ["first"], "{name}");
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn a_failed_preparation_leaves_the_step_waiting_with_a_reason() {
    let (mut runtime, root, project) = teams_runtime();
    let first = claim(&mut runtime, &project, "first");
    let fake = install_fake(&mut runtime, &first);
    *fake.failure.lock().unwrap() = Some(EvaluationWorkspaceFailure::RemoteUnavailable);
    let prepared = prepare(&mut runtime, &first);
    let result = runtime
        .settle_evaluation_workspace(&first, prepared)
        .unwrap()
        .expect("nothing may start without its workspace");
    assert_eq!(result["status"], "idle");
    let answer = answer(&runtime).expect("the step says why it waits");
    assert_eq!(answer.verdict, PlaybookStepVerdict::Waiting);
    assert!(answer.evidence.contains("could not fetch"));
    assert!(answer.evidence.contains("gh auth status"));
    assert!(runtime.playbook_evaluation.evaluations.is_empty());
    assert!(runtime.playbook_evaluation.workspaces.leases.is_empty());
    let delivered = runtime.take_unattended_evaluation_verdicts();
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].0, project);
    assert!(
        !runtime
            .store
            .playbook_evaluations()
            .iter()
            .any(|record| record.outcome == PlaybookEvaluationOutcome::InProgress)
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn every_failure_names_an_action_within_the_evidence_limit() {
    use EvaluationWorkspaceFailure as Failure;
    for failure in [
        Failure::RepositoryUnavailable,
        Failure::RemoteUnavailable,
        Failure::CommitMissing,
        Failure::StorageFailed,
        Failure::TimedOut,
        Failure::GitUnavailable,
        Failure::Failed,
    ] {
        let evidence = failure.evidence();
        assert!(evidence.len() <= 600);
        assert!(evidence.contains("admin should"));
        assert!(!evidence.contains('/') && !evidence.contains("http"));
    }
}

#[test]
fn a_head_that_moves_during_preparation_is_claimed_again() {
    let (mut runtime, root, project) = teams_runtime();
    let first = claim(&mut runtime, &project, "first");
    install_fake(&mut runtime, &first);
    let prepared = prepare(&mut runtime, &first);
    move_head(&mut runtime, &root);
    let settled = runtime
        .settle_evaluation_workspace(&first, prepared)
        .unwrap();
    assert!(settled.is_some(), "the old head must not be judged");
    assert!(runtime.playbook_evaluation.workspaces.leases.is_empty());
    assert!(answer(&runtime).is_none());
    let next = runtime
        .claim_next_playbook_step_or_idle(
            &project,
            "next".into(),
            termloop_platform::current_epoch_ms() + 10 * 60 * 1_000,
        )
        .unwrap();
    assert_eq!(
        runtime
            .claimed_step_head_oid(next.capability.as_ref().unwrap())
            .as_deref(),
        Some(HEAD_B)
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn without_a_workspace_the_evaluator_never_starts_in_the_project_checkout() {
    let (mut runtime, root, project) = teams_runtime();
    let first = claim(&mut runtime, &project, "first");
    let PlaybookEvaluationLaunch::Skipped(result) =
        runtime.plan_playbook_evaluation(&first).unwrap()
    else {
        panic!("no evaluator without a leased workspace");
    };
    assert_eq!(result["evaluation"]["reason"], "evaluatorUnavailable");
    std::fs::remove_dir_all(root).unwrap();
}

/// Turns the pipeline's first step into "Merged to `branch`" and returns what
/// the second step's evaluator judges.
fn commit_after_landing(landing: Option<&str>) -> EvaluationCommit {
    let (mut runtime, root, project) = teams_runtime();
    let mut playbook = runtime
        .store
        .playbook_for_project(&project)
        .unwrap()
        .clone();
    playbook.milestones[0].deterministic_check =
        Some(termloop_domain::PlaybookDeterministicCheck {
            kind: PlaybookDeterministicCheckKind::ChangeReachedBranch,
            base_branch: Some("development".into()),
        });
    let first = claim(&mut runtime, &project, "first");
    let capability = first.capability.clone().unwrap();
    let task_id = runtime.claimed_step_task_id(&capability).unwrap();
    let reached = CoreRuntime::evaluation_commit_at(
        &playbook,
        &playbook.milestones[1].id,
        |branch| {
            assert_eq!(branch, "development");
            landing.map(|landing| (landing.to_owned(), None))
        },
        Some(HEAD_A.into()),
    );
    // The step before the merge judges the pull request itself.
    assert_eq!(
        runtime.evaluation_commit(&capability, &task_id),
        EvaluationCommit::PullRequestHead {
            head: Some(HEAD_A.into())
        }
    );
    std::fs::remove_dir_all(root).unwrap();
    reached
}

#[test]
fn a_step_after_the_merge_judges_the_landed_commit_or_the_branch_tip() {
    assert_eq!(
        commit_after_landing(Some(HEAD_B)),
        EvaluationCommit::Landed {
            branch: "development".into(),
            commit: Some(HEAD_B.into()),
            change: None,
        }
    );
    assert_eq!(
        commit_after_landing(None),
        EvaluationCommit::Landed {
            branch: "development".into(),
            commit: None,
            change: None,
        }
    );
}
