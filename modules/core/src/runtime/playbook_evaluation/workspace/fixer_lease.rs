//! Workspaces for the agents that change a pull request. They share the pool
//! and its limits with the evaluators: such a run also starts from one exact
//! commit in a container of its own.

use std::sync::Arc;

use termloop_domain::{PlaybookRunCommands, ProjectRunEnvironment};

use super::{
    EvaluationCommit, EvaluationWorkspacePlan, Lease, NO_FREE_WORKSPACE, PreparedEvaluation,
    RunContainerPlan,
};
use crate::CoreRuntime;
use crate::runtime::playbook_evaluation::run_commands::EndedRunContainer;
use crate::runtime::playbook_evaluation::run_container::{
    CONTAINER_RUNTIME_UNAVAILABLE, RunContainer,
};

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
        let feedback = self.watched_feedback_plan(self.fixer_milestone(project_id, milestone_id));
        let plan = self.lease_change_workspace(
            run_id,
            project_id,
            Some(task_id),
            EvaluationCommit::PullRequestHead {
                head: Some(head.to_owned()),
            },
            environment,
        )?;
        Ok(EvaluationWorkspacePlan { feedback, ..plan })
    }

    /// The same at the newest commit of `branch`, for work no Task exists for.
    pub(crate) fn lease_work_workspace(
        &mut self,
        run_id: &str,
        project_id: &str,
        branch: &str,
        environment: ProjectRunEnvironment,
    ) -> Result<EvaluationWorkspacePlan, &'static str> {
        self.lease_change_workspace(
            run_id,
            project_id,
            None,
            EvaluationCommit::Landed {
                branch: branch.to_owned(),
                commit: None,
            },
            environment,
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
        self.playbook_evaluation.workspaces.leases.insert(
            run_id.to_owned(),
            Lease {
                project_id: project_id.to_owned(),
                slot,
                commit: request.commit.clone(),
                prepared: None,
                session_id: None,
                run: None,
                cache: None,
                container: None,
                ending: false,
                commands: PlaybookRunCommands::default(),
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
        })
    }

    fn lease_change_workspace(
        &mut self,
        run_id: &str,
        project_id: &str,
        task_id: Option<&str>,
        commit: EvaluationCommit,
        environment: ProjectRunEnvironment,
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
        let slot = pool
            .free_slot(project_id)
            .filter(|_| !pool.containers_are_full())
            .ok_or(NO_FREE_WORKSPACE)?;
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
                cache: cache.volume().map(str::to_owned),
                container: None,
                ending: false,
                commands: PlaybookRunCommands::default(),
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
            }),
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
