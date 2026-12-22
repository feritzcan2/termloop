//! `project.cloneGitHubRepository`: an admin adds a github.com repository as
//! a Project from a browser without naming a server path.
//!
//! One clone runs at a time. The clone and its registration run in a detached
//! task, so a closed connection or `control.cancel` cannot stop it between
//! the checkout landing and the Project being registered; Git's own deadline
//! bounds it.

use std::path::PathBuf;
use std::sync::Arc;

use termloop_core::CoreError;
use termloop_core::project::ProjectCloneRefusal;

use super::super::super::AppState;
use super::super::super::invalidation::{CommitImpact, queue_changed_commit_invalidation};

/// Serializes clones (core clears the staging directory an earlier,
/// interrupted clone left behind, which is safe only while no other runs) and
/// holds the daemon state directory clones go under.
#[derive(Clone)]
pub(in crate::app) struct ProjectCloneGate {
    lock: Arc<tokio::sync::Mutex<()>>,
    state_directory: Arc<PathBuf>,
}

impl ProjectCloneGate {
    pub(in crate::app) fn new(state_directory: PathBuf) -> Self {
        Self {
            lock: Arc::new(tokio::sync::Mutex::new(())),
            state_directory: Arc::new(state_directory),
        }
    }
}

pub(in crate::app::control) async fn clone_github_project(
    params: serde_json::Value,
    state: &AppState,
) -> Result<serde_json::Value, CoreError> {
    let gate = state.project_clones.clone();
    let Ok(guard) = gate.lock.clone().try_lock_owned() else {
        return Err(CoreError::ProjectCloneRefused(ProjectCloneRefusal::Busy));
    };
    let plan = state
        .core
        .lock()
        .await
        .plan_github_project_clone(params, &gate.state_directory)?;
    let state = state.clone();
    let job = tokio::spawn(async move {
        let _guard = guard;
        let cloned = tokio::task::spawn_blocking(move || plan.execute())
            .await
            .map_err(|_| CoreError::ProjectCloneRefused(ProjectCloneRefusal::Failed))??;
        let (result, previous_revision, current_revision) = {
            let mut core = state.core.lock().await;
            let previous_revision = core.state_revision();
            let result = core.complete_github_project_clone(&cloned);
            (result, previous_revision, core.state_revision())
        };
        match result {
            Ok(project) => {
                queue_changed_commit_invalidation(
                    &state,
                    CommitImpact::Project,
                    previous_revision,
                    current_revision,
                )
                .await;
                Ok(project)
            }
            Err(error) => {
                let _ = tokio::task::spawn_blocking(move || cloned.discard()).await;
                Err(error)
            }
        }
    });
    job.await
        .map_err(|_| CoreError::ProjectCloneRefused(ProjectCloneRefusal::Failed))?
}
