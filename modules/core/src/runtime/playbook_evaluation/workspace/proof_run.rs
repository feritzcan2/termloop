//! A second, clean container of the commit a workspace stands at, in which the
//! server itself repeats what an agent found out in the first one.

use std::path::PathBuf;
use std::sync::Arc;

use termloop_domain::PlaybookStepWayCommand;

use super::{
    ContainerRuntime, EvaluationWorkspace, EvaluationWorkspaceFailure, EvaluationWorkspacePlan,
    EvaluationWorkspaceProvider, EvaluationWorkspaceRequest, OwnDocker, PreparedEvaluation,
    ProjectRunEnvironment, RunCacheMount, RunContainerRequest,
};
use termloop_teams_containers::{CommandUser, PreparedRun, RunCommandRefusal, RunContainerFailure};

#[derive(Clone)]
pub(crate) struct ProofRun {
    provider: Arc<dyn EvaluationWorkspaceProvider>,
    containers: Arc<ContainerRuntime>,
    environment: ProjectRunEnvironment,
    cache: RunCacheMount,
    request: EvaluationWorkspaceRequest,
    workspace: EvaluationWorkspace,
    docker: OwnDocker,
}

/// Why a way was not proven.
pub(crate) enum Unproven {
    /// The server could not try it now, which says nothing about it.
    NotTried,
    Failed {
        reason: String,
        output: Option<String>,
    },
}

impl EvaluationWorkspacePlan {
    /// The preparation, and what repeats commands in a clean container of the
    /// same commit. Blocking, like `prepare`.
    pub(crate) fn prepare_to_prove(
        self,
    ) -> Result<(PreparedEvaluation, ProofRun), EvaluationWorkspaceFailure> {
        let provider = self.provider.clone();
        let mut request = self.request.clone();
        let (containers, environment, cache, has_docker) = self
            .run
            .as_ref()
            .map(|run| {
                (
                    run.containers.clone(),
                    run.environment.clone(),
                    run.cache.clone(),
                    run.has_docker,
                )
            })
            .ok_or(EvaluationWorkspaceFailure::Failed)?;
        // Of its own, so it neither ends nor measures the agent's container.
        request.run_id = termloop_platform::generate_uuid_v4();
        let prepared = self.prepare()?;
        let proof = ProofRun {
            provider,
            containers,
            environment,
            cache,
            request,
            workspace: prepared.workspace.clone(),
            // Only what already landed runs here.
            docker: if has_docker {
                OwnDocker::Started
            } else {
                OwnDocker::Off
            },
        };
        Ok((prepared, proof))
    }
}

impl ProofRun {
    /// Runs the commands in order, each of which has to end with 0. Blocking,
    /// for as long as they take.
    pub(crate) fn repeats(&self, commands: &[PlaybookStepWayCommand]) -> Result<(), Unproven> {
        let started = self.start().map_err(|_| Unproven::NotTried)?;
        let result = commands
            .iter()
            .enumerate()
            .try_for_each(|(index, command)| Self::repeat(&started, index, command));
        started.container.remove();
        self.containers.take_measured(&self.request.run_id);
        result
    }

    fn start(&self) -> Result<PreparedRun, RunContainerFailure> {
        let git = self.provider.git_for_a_copy(&self.request, &self.workspace);
        self.containers.start(&RunContainerRequest {
            run_id: self.request.run_id.clone(),
            environment: self.environment.clone(),
            source: PathBuf::from(&self.workspace.directory),
            git: self.containers.noting_no_git(git),
            cache: self.cache.clone(),
            makes_image: false,
            docker: self.docker,
        })
    }

    fn repeat(
        run: &PreparedRun,
        index: usize,
        command: &PlaybookStepWayCommand,
    ) -> Result<(), Unproven> {
        let user = if command.as_root {
            CommandUser::Root
        } else if command.downloads {
            CommandUser::Own
        } else {
            CommandUser::OwnWithoutProxy
        };
        let number = index + 1;
        let output = run
            .container
            .run_unseen(&command.command, None, user)
            .map_err(|refusal| match refusal {
                RunCommandRefusal::NoRoot
                | RunCommandRefusal::DiskLimit
                | RunCommandRefusal::TimeLimit => Unproven::Failed {
                    reason: format!("Command {number} did not run in a clean container: {refusal}"),
                    output: None,
                },
                _ => Unproven::NotTried,
            })?;
        let problem = match output.exit_code {
            Some(0) => return Ok(()),
            Some(code) => format!("ended with {code}"),
            None => "was stopped at its time limit".into(),
        };
        Err(Unproven::Failed {
            reason: format!("Command {number} {problem} in a clean container of the same commit."),
            output: Some(output.output),
        })
    }
}
