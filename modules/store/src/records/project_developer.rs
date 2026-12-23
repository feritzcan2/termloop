use termloop_domain::ProjectDevelopers;

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

pub(crate) fn records_are_invalid(state: &CurrentState) -> bool {
    let mut projects = std::collections::HashSet::new();
    state.project_developers.iter().any(|record| {
        !record.is_valid()
            || !projects.insert(&record.project_id)
            || !state
                .projects
                .iter()
                .any(|project| project.id == record.project_id)
            || record.changes.iter().any(|change| {
                !state
                    .tasks
                    .iter()
                    .any(|task| task.id == change.task_id && task.project_id == record.project_id)
            })
    })
}

/// A deleted Task is nobody's change any more.
pub(crate) fn forget_task(state: &mut CurrentState, task_id: &str) {
    for record in &mut state.project_developers {
        record.changes.retain(|change| change.task_id != task_id);
    }
    state.project_developers.retain(|record| !record.is_empty());
}

/// Puts one Project's record in `next`; an empty one is not kept.
pub(crate) fn put(next: &mut CurrentState, record: ProjectDevelopers) {
    match next
        .project_developers
        .iter()
        .position(|known| known.project_id == record.project_id)
    {
        Some(index) if record.is_empty() => {
            next.project_developers.remove(index);
        }
        Some(index) => next.project_developers[index] = record,
        None if record.is_empty() => {}
        None => next.project_developers.push(record),
    }
}

/// Whether one Project works for chosen people only.
pub(crate) fn chosen_only(state: &CurrentState, project_id: &str) -> bool {
    state
        .task_source_configurations
        .iter()
        .any(|source| source.project_id == project_id && source.only_enabled_developers)
}

/// Follows a changed source in the same commit: choosing people starts with
/// nobody, and once it ends nothing from before is made up for.
pub(crate) fn follow_choice(
    next: &mut CurrentState,
    project_id: &str,
    chosen_before: bool,
    now: u64,
) {
    let chosen = chosen_only(next, project_id);
    if chosen == chosen_before {
        return;
    }
    let mut record = next
        .project_developers
        .iter()
        .find(|record| record.project_id == project_id)
        .cloned()
        .unwrap_or_else(|| ProjectDevelopers::new(project_id));
    if chosen {
        record.turn_everyone_off(now);
    } else {
        record.everyone_on_since_epoch_ms = Some(now);
    }
    put(next, record);
}

impl Store {
    /// Whether one Project works for chosen people only.
    pub fn only_enabled_developers(&self, project_id: &str) -> bool {
        chosen_only(&self.state, project_id)
    }

    pub fn project_developers(&self, project_id: &str) -> Option<&ProjectDevelopers> {
        self.state
            .project_developers
            .iter()
            .find(|record| record.project_id == project_id)
    }

    /// Records the developers of one Project. Nothing is written when nothing
    /// changed; the result says whether something did.
    pub fn record_project_developers(
        &mut self,
        _authority: &CoreWriteAuthority,
        record: ProjectDevelopers,
    ) -> Result<bool, StoreError> {
        let unchanged = match self.project_developers(&record.project_id) {
            Some(known) => *known == record,
            None => record.is_empty(),
        };
        if unchanged {
            return Ok(false);
        }
        let previous = self.state.clone();
        put(&mut self.state, record);
        if records_are_invalid(&self.state) {
            self.state = previous;
            return Err(StoreError::ConstraintViolation);
        }
        self.commit_or_restore(previous).map(|_| true)
    }
}
