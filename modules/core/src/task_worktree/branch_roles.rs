//! Which worktree-observed branches are the Task's own work.
//!
//! A Task's worktree may check out many branches: the Task branch, branches
//! the Agent opened for the same work (a ticket-named branch, a cherry-pick
//! branch cut from another base), local copies of integration branches, and
//! branches another Task owns. Every reader that treats a recorded branch as
//! the Task's own (pull request gates, commit gates, the Git-host list, the
//! evaluator's context) asks this one rule, so they never disagree.

use termloop_domain::{TaskBranchMembership, TaskRecord};

use super::task_records::display_branch_ref;
use crate::CoreRuntime;

/// How a recorded branch relates to its Task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TaskBranchRole {
    /// Opened in the Task's worktree for the Task's work.
    Associated,
    /// A branch work integrates into: the Task's recorded base, a Playbook
    /// pull request target, or a local copy of a remote branch of the same
    /// name. Checking it out does not make it the Task's work.
    BaseBranch,
    /// Another Task of the Project holds it as its own branch.
    HeldByOtherTask(String),
}

impl TaskBranchRole {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::Associated => "associated",
            Self::BaseBranch => "baseBranch",
            Self::HeldByOtherTask(_) => "heldByOtherTask",
        }
    }

    pub(crate) fn held_by_task_id(&self) -> Option<String> {
        match self {
            Self::HeldByOtherTask(task_id) => Some(task_id.clone()),
            _ => None,
        }
    }
}

impl CoreRuntime {
    /// The role of `ref_name` (`refs/heads/...`) in `task`'s repository.
    pub(crate) fn task_branch_role(
        &self,
        task: &TaskRecord,
        repository_root: &str,
        ref_name: &str,
        parent_ref_name: Option<&str>,
    ) -> TaskBranchRole {
        let Some(name) = ref_name.strip_prefix("refs/heads/") else {
            return TaskBranchRole::BaseBranch;
        };
        let recorded_base = task
            .branch
            .as_ref()
            .and_then(|binding| self.task_recorded_branch_base(&task.id, binding))
            .and_then(|(reference, _)| display_branch_ref(&reference));
        let playbook_target = self
            .store
            .playbook_for_project(&task.project_id)
            .is_some_and(|playbook| {
                playbook.milestones.iter().any(|milestone| {
                    milestone
                        .deterministic_check
                        .as_ref()
                        .and_then(|check| check.base_branch.as_deref())
                        == Some(name)
                })
            });
        if recorded_base.as_deref() == Some(name)
            || playbook_target
            || parent_ref_name.is_some_and(|parent| is_local_copy(name, parent))
        {
            return TaskBranchRole::BaseBranch;
        }
        match self.store.tasks().iter().find(|candidate| {
            candidate.id != task.id
                && candidate.project_id == task.project_id
                && candidate.branch.as_ref().is_some_and(|binding| {
                    binding.repository_root == repository_root && binding.name == name
                })
        }) {
            Some(holder) => TaskBranchRole::HeldByOtherTask(holder.id.clone()),
            None => TaskBranchRole::Associated,
        }
    }

    /// The Task's recorded branches, other than its own Task branch, that are
    /// its own work, in membership order.
    pub(crate) fn task_associated_branches(&self, task: &TaskRecord) -> Vec<&TaskBranchMembership> {
        let Some(binding) = task.branch.as_ref() else {
            return Vec::new();
        };
        let primary = format!("refs/heads/{}", binding.name);
        self.store
            .task_branch_sets()
            .iter()
            .filter(|set| set.task_id == task.id)
            .flat_map(|set| &set.memberships)
            .filter(|membership| {
                membership.repository_root == binding.repository_root
                    && membership.ref_name != primary
                    && self.task_branch_role(
                        task,
                        &membership.repository_root,
                        &membership.ref_name,
                        membership.parent_ref_name.as_deref(),
                    ) == TaskBranchRole::Associated
            })
            .collect()
    }
}

/// Whether branch `name` was created as a local copy of a same-named branch,
/// as `git switch master` does from `origin/master`. Git records the start
/// point as typed, so `origin/master` may arrive as `refs/heads/origin/master`.
fn is_local_copy(name: &str, parent: &str) -> bool {
    let parent = parent
        .strip_prefix("refs/remotes/")
        .or_else(|| parent.strip_prefix("refs/heads/"))
        .unwrap_or(parent);
    parent
        .strip_suffix(name)
        .is_some_and(|remote| remote.ends_with('/') && remote.len() > 1)
}

#[cfg(test)]
mod tests {
    use super::is_local_copy;

    #[test]
    fn a_same_named_remote_start_point_is_a_local_copy() {
        assert!(is_local_copy("master", "refs/heads/origin/master"));
        assert!(is_local_copy("master", "refs/remotes/origin/master"));
        assert!(!is_local_copy(
            "NUCLEUS-3287-MASTER",
            "refs/heads/origin/master"
        ));
        assert!(!is_local_copy("master", "refs/heads/master-old"));
        assert!(!is_local_copy("feature", "refs/heads/feature"));
        assert!(is_local_copy("release/2.0", "origin/release/2.0"));
    }
}
