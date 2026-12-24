//! The folders runs work in, by Project: its pool of checkouts and its clone,
//! what uses them and how large they are.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{folders_in, name_run};
use crate::project::MANAGED_REPOSITORIES_DIRECTORY;
use crate::runtime::playbook_evaluation::workspace_worktree::EVALUATION_WORKTREES_DIRECTORY;
use crate::runtime::work_folders::ProjectWorkFolders;
use crate::{EVALUATION_WORKSPACES_PER_PROJECT, ServerActivity};

/// Projects a report lists.
const PROJECTS_MAX: usize = 500;

/// A folder of the server that belongs to a Project, for measuring it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum ProjectFolder {
    Pool(String),
    Repository(String),
}

/// A repository this server cloned.
pub(super) struct Clone {
    pub(super) path: PathBuf,
    /// Below the state directory.
    pub(super) name: String,
    /// As the system spells it, which is how its Project has it.
    spelled: PathBuf,
}

impl Clone {
    pub(super) fn holds(&self, project_folder: &Path) -> bool {
        project_folder.starts_with(&self.spelled) || project_folder.starts_with(&self.path)
    }
}

/// Blocking.
pub(super) fn clones_in(state_directory: &Path) -> Vec<Clone> {
    let root = state_directory.join(MANAGED_REPOSITORIES_DIRECTORY);
    let mut clones = Vec::new();
    for owner in folders_in(&root) {
        for name in folders_in(&root.join(&owner)) {
            let path = root.join(&owner).join(&name);
            if let Ok(spelled) = termloop_platform::canonical_existing_directory_path(&path) {
                clones.push(Clone {
                    path,
                    name: format!("{MANAGED_REPOSITORIES_DIRECTORY}/{owner}/{name}"),
                    spelled,
                });
            }
        }
    }
    clones
}

fn pool(state_directory: &Path, project_id: &str) -> PathBuf {
    state_directory
        .join(EVALUATION_WORKTREES_DIRECTORY)
        .join(project_id)
}

/// The folders to measure. Projects in one clone share its size. Blocking.
pub(super) fn project_folders(
    state_directory: &Path,
    activity: &ServerActivity,
) -> Vec<(ProjectFolder, PathBuf)> {
    let clones = clones_in(state_directory);
    activity
        .projects
        .iter()
        .flat_map(|(id, folder)| {
            let clone = clones.iter().find(|clone| clone.holds(folder));
            [(ProjectFolder::Pool(id.clone()), pool(state_directory, id))]
                .into_iter()
                .chain(
                    clone.map(|clone| (ProjectFolder::Repository(id.clone()), clone.path.clone())),
                )
        })
        .collect()
}

/// Blocking, but it measures nothing.
pub(super) fn rows(
    state_directory: &Path,
    folders: &[ProjectWorkFolders],
    sizes: Option<&HashMap<ProjectFolder, u64>>,
) -> Vec<Value> {
    folders
        .iter()
        .take(PROJECTS_MAX)
        .map(|project| {
            let id = &project.project_id;
            let busy = project.busy.iter().map(|place| {
                let mut row = json!({ "sinceEpochMs": place.since_epoch_ms });
                name_run(&mut row, &place.run);
                if let Some(step) = &place.step {
                    row["step"] = json!(step);
                }
                if place.warm_up {
                    row["cacheWarmUp"] = json!(true);
                }
                row
            });
            let mut row = json!({
                "projectId": id,
                "placeCount": EVALUATION_WORKSPACES_PER_PROJECT,
                "busy": busy.collect::<Vec<_>>(),
                "waitingCount": project.waiting,
                "everUsed": !project.busy.is_empty() || pool(state_directory, id).is_dir(),
            });
            for (name, folder) in [
                ("placesBytes", ProjectFolder::Pool(id.clone())),
                ("repositoryBytes", ProjectFolder::Repository(id.clone())),
            ] {
                if let Some(bytes) = sizes.and_then(|sizes| sizes.get(&folder)) {
                    row[name] = json!(bytes);
                }
            }
            row
        })
        .collect()
}
