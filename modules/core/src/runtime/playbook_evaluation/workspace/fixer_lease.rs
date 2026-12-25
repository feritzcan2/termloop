//! Workspaces for the agents that change a pull request. They share the pool
//! and its limits with the evaluators: such a run also starts from one exact
//! commit in a container of its own.

use std::sync::Arc;
use termloop_observability::ContainerRunKind;

use termloop_domain::{AgentRunKind, AgentWorkRecord, PlaybookRunCommands, ProjectRunEnvironment};

use super::{
    EvaluationCommit, EvaluationWorkspacePlan, Lease, LeaseUse, NO_FREE_WORKSPACE,
    PreparedEvaluation, RunContainerPlan,
};
use crate::CoreRuntime;
use crate::runtime::playbook_evaluation::run_commands::EndedRunContainer;
use crate::runtime::server_activity::title;
use termloop_teams_containers::{CONTAINER_RUNTIME_UNAVAILABLE, RunContainer};

/// The wait reason when the checkout itself cannot be prepared.
pub(crate) const FIXER_WORKSPACE_FAILED: &str = "workspaceFailed";

impl EvaluationWorkspacePlan {
    /// Names the repository a run without a pull request works in.
    pub(crate) fn with_repository(mut self, repository: String) -> Self {
        self.request.repository = Some(repository);
        self
    }
}

impl CoreRuntime {
    /// Leases a workspace at `head` for a fixer of `milestone_id`, or names why there is none now.
    pub(crate) fn lease_fixer_workspace(
        &mut self,
        run_id: &str,
        project_id: &str,
        task_id: &str,
        milestone_id: &str,
        head: &str,
        environment: ProjectRunEnvironment,
    ) -> Result<EvaluationWorkspacePlan, &'static str> {
        let milestone = self.fixer_milestone(project_id, milestone_id);
        let feedback = self.watched_feedback_plan(milestone);
        let used_for = LeaseUse::by_run(
            project_id,
            AgentRunKind::Fix,
            run_id,
            self.title_of_task(task_id),
            milestone.map(|milestone| milestone.title.clone()),
        );
        let plan = self.lease_change_workspace(
            run_id,
            project_id,
            Some(task_id),
            EvaluationCommit::PullRequestHead {
                head: Some(head.to_owned()),
            },
            environment,
            used_for,
        )?;
        Ok(EvaluationWorkspacePlan { feedback, ..plan })
    }

    /// The same at the newest commit of its base branch, for work no Task exists for.
    pub(crate) fn lease_work_workspace(
        &mut self,
        run_id: &str,
        work: &AgentWorkRecord,
        environment: ProjectRunEnvironment,
    ) -> Result<EvaluationWorkspacePlan, &'static str> {
        self.lease_change_workspace(
            run_id,
            &work.project_id,
            None,
            EvaluationCommit::Landed {
                branch: work.base_branch.clone(),
                commit: None,
                change: None,
            },
            environment,
            LeaseUse::by_run(
                &work.project_id,
                AgentRunKind::Work,
                &work.id,
                Some(title(&work.title)),
                None,
            ),
        )
    }

    /// The same for the helper that finds out how a step is best done. It
    /// never gets the change: only what the Project's branch already holds.
    pub(crate) fn lease_step_help_workspace(
        &mut self,
        run_id: &str,
        project_id: &str,
        step_title: &str,
        environment: ProjectRunEnvironment,
    ) -> Result<EvaluationWorkspacePlan, &'static str> {
        let branch = self
            .tracked_branches(project_id)
            .into_iter()
            .next()
            .ok_or(FIXER_WORKSPACE_FAILED)?;
        self.lease_change_workspace(
            run_id,
            project_id,
            None,
            EvaluationCommit::Landed {
                branch,
                commit: None,
                change: None,
            },
            environment,
            LeaseUse::by_run(
                project_id,
                AgentRunKind::StepHelp,
                run_id,
                Some(title(step_title)),
                Some(step_title.to_owned()),
            ),
        )
    }

    /// A checkout at `head` without a container, for an agent action that works
    /// with the repository and runs no commands. It takes the place of an
    /// evaluation, not of a container.
    pub(crate) fn lease_repository_workspace(
        &mut self,
        run_id: &str,
        project_id: &str,
        task_id: &str,
        head: &str,
    ) -> Result<EvaluationWorkspacePlan, &'static str> {
        let pool = &self.playbook_evaluation.workspaces;
        let provider = pool.provider.clone().ok_or(FIXER_WORKSPACE_FAILED)?;
        let slot = pool.free_slot(project_id).ok_or(NO_FREE_WORKSPACE)?;
        let commit = EvaluationCommit::PullRequestHead {
            head: Some(head.to_owned()),
        };
        let request = self
            .evaluation_workspace_request(run_id, project_id, task_id, slot, commit)
            .map_err(|_| FIXER_WORKSPACE_FAILED)?;
        let step = self
            .store
            .playbook_action_runs()
            .iter()
            .find(|run| run.id == run_id)
            .map(|run| run.milestone_title.clone());
        let used_for = LeaseUse::by_run(
            project_id,
            AgentRunKind::Action,
            run_id,
            self.title_of_task(task_id),
            step,
        );
        self.playbook_evaluation.workspaces.leases.insert(
            run_id.to_owned(),
            Lease {
                project_id: project_id.to_owned(),
                slot,
                commit: request.commit.clone(),
                prepared: None,
                session_id: None,
                run: None,
                kind: ContainerRunKind::Run,
                ended_as: None,
                cache: None,
                container: None,
                ending: false,
                commands: PlaybookRunCommands::default(),
                used_for,
            },
        );
        // What CI and the pull request say, its agent asks GitHub itself.
        Ok(EvaluationWorkspacePlan {
            provider,
            ci_source: None,
            facts_source: None,
            feedback: None,
            request,
            run: None,
            gives_rules: false,
            own_pull_requests: Vec::new(),
        })
    }

    fn lease_change_workspace(
        &mut self,
        run_id: &str,
        project_id: &str,
        task_id: Option<&str>,
        commit: EvaluationCommit,
        environment: ProjectRunEnvironment,
        used_for: LeaseUse,
    ) -> Result<EvaluationWorkspacePlan, &'static str> {
        let pool = &self.playbook_evaluation.workspaces;
        let containers = pool
            .containers
            .clone()
            .ok_or(CONTAINER_RUNTIME_UNAVAILABLE)?;
        let provider = pool.provider.clone().ok_or(FIXER_WORKSPACE_FAILED)?;
        // CI says nothing about work that does not exist yet.
        let ci_source = pool.ci_source.clone().filter(|_| task_id.is_some());
        let facts_source = pool.facts_source.clone();
        let slot = self.place_for_container(project_id)?;
        let cache = self.run_cache_mount(project_id);
        let request = self
            .evaluation_workspace_request(
                run_id,
                project_id,
                task_id.unwrap_or_default(),
                slot,
                commit,
            )
            .map_err(|_| FIXER_WORKSPACE_FAILED)?;
        self.playbook_evaluation.workspaces.leases.insert(
            run_id.to_owned(),
            Lease {
                project_id: project_id.to_owned(),
                slot,
                commit: request.commit.clone(),
                prepared: None,
                session_id: None,
                run: Some(environment.clone()),
                kind: ContainerRunKind::Run,
                ended_as: None,
                cache: cache.volume().map(str::to_owned),
                container: None,
                ending: false,
                commands: PlaybookRunCommands::default(),
                used_for,
            },
        );
        Ok(EvaluationWorkspacePlan {
            provider,
            ci_source,
            facts_source,
            feedback: None,
            request,
            run: Some(RunContainerPlan {
                containers,
                environment,
                cache,
                tree: self.kept_tree(project_id),
                has_docker: self.gives_docker_to_jobs(project_id),
            }),
            gives_rules: true,
            own_pull_requests: self.own_pull_requests(project_id),
        })
    }

    /// From here on the lease answers for the container.
    pub(crate) fn settle_fixer_workspace(&mut self, run_id: &str, prepared: &PreparedEvaluation) {
        let container = prepared.run.as_ref().map(|run| run.container.clone());
        let pool = &mut self.playbook_evaluation.workspaces;
        match (pool.leases.get_mut(run_id), container) {
            (Some(lease), container) => {
                lease.container = container;
                lease.prepared = Some((prepared.clone(), termloop_platform::current_epoch_ms()));
            }
            (None, Some(container)) => pool
                .ended_containers
                .push(EndedRunContainer::new(run_id, container)),
            (None, None) => {}
        }
    }

    /// Ends the lease of a run that never started an agent.
    pub(crate) fn end_fixer_workspace(&mut self, run_id: &str) {
        self.end_evaluation_workspace_lease(run_id);
    }

    /// The run's container while the run may still use it.
    pub(crate) fn leased_fixer_container(
        &self,
        run_id: &str,
        session_id: &str,
    ) -> Option<Arc<RunContainer>> {
        self.playbook_evaluation
            .workspaces
            .leases
            .get(run_id)
            .filter(|lease| lease.session_id.as_deref() == Some(session_id))
            .and_then(|lease| lease.container.clone())
    }
}
