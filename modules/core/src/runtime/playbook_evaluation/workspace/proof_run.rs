//! A second, clean container of the commit a workspace stands at, in which the
//! server itself repeats what an agent found out in the first one.

use std::path::PathBuf;
use std::sync::Arc;

use termloop_domain::{PlaybookStepLeftOut, PlaybookStepWay, PlaybookStepWayCommand};

use super::{
    ContainerRuntime, EvaluationWorkspace, EvaluationWorkspaceFailure, EvaluationWorkspacePlan,
    EvaluationWorkspaceProvider, EvaluationWorkspaceRequest, KeptTree, OwnDocker,
    PreparedEvaluation, ProjectRunEnvironment, RunCacheMount, RunContainerRequest,
};
use termloop_teams_containers::{
    CommandUser, PreparedRun, RunCommandOutput, RunCommandRefusal, RunContainerFailure,
};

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
    /// same commit. Neither begins from a kept build: a way that leans on one
    /// would leave out what others have to run. Blocking, like `prepare`.
    pub(crate) fn prepare_to_prove(
        mut self,
    ) -> Result<(PreparedEvaluation, ProofRun), EvaluationWorkspaceFailure> {
        if let Some(run) = &mut self.run {
            run.tree = KeptTree::None;
        }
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
    /// The commit all of it is about.
    pub(crate) fn commit(&self) -> &str {
        &self.workspace.commit
    }

    /// Runs the commands in order, each of which has to end with 0, and then
    /// what is left out, which has to fail here as well. Blocking, for as long
    /// as they take.
    pub(crate) fn repeats(&self, way: &PlaybookStepWay) -> Result<(), Unproven> {
        let started = self.start().map_err(|_| Unproven::NotTried)?;
        let result = way
            .commands
            .iter()
            .enumerate()
            .try_for_each(|(index, command)| Self::repeat(&started, index, command))
            .and_then(|()| {
                way.left_out
                    .iter()
                    .try_for_each(|left_out| Self::fails_too(&started, left_out))
            });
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
            tree: KeptTree::None,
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
        let output = Self::run(run, &command.command, user, &format!("Command {number}"))?;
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

    /// What works on the tracked branch is never left out: it would hide what
    /// a change breaks.
    fn fails_too(run: &PreparedRun, left_out: &PlaybookStepLeftOut) -> Result<(), Unproven> {
        let what = format!("shownBy of \"{}\"", left_out.tests);
        let output = Self::run(run, &left_out.shown_by, CommandUser::OwnWithoutProxy, &what)?;
        let problem = match output.exit_code {
            Some(0) => {
                "works in a clean container of the same commit, so nothing of it may be left out"
            }
            Some(126 | 127) => "could not be started, which shows nothing about the tests",
            Some(_) => return Ok(()),
            None => {
                "was stopped at its time limit, which shows nothing: give a hanging test a limit of its own"
            }
        };
        Err(Unproven::Failed {
            reason: format!("{what} {problem}."),
            output: Some(output.output),
        })
    }

    fn run(
        run: &PreparedRun,
        command: &str,
        user: CommandUser,
        what: &str,
    ) -> Result<RunCommandOutput, Unproven> {
        run.container
            .run_unseen(command, None, user)
            .map_err(|refusal| match refusal {
                RunCommandRefusal::NoRoot
                | RunCommandRefusal::DiskLimit
                | RunCommandRefusal::TimeLimit => Unproven::Failed {
                    reason: format!("{what} did not run in a clean container: {refusal}"),
                    output: None,
                },
                _ => Unproven::NotTried,
            })
    }
}
