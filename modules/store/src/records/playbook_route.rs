use termloop_domain::{
    PlaybookActionRun, PlaybookRouteMove, PlaybookStepProgress, PlaybookTaskRoute,
};

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

impl Store {
    /// The current path of every Task that walks a Playbook with exits.
    pub fn playbook_task_routes(&self) -> &[PlaybookTaskRoute] {
        &self.state.playbook_task_routes
    }

    /// The Task's path in the line of its pull request, which is its only one
    /// unless the Playbook has independent lines.
    pub fn playbook_task_route(&self, task_id: &str) -> Option<&PlaybookTaskRoute> {
        self.playbook_line_route(task_id, None)
    }

    /// The Task's path in the line that `line_start` starts.
    pub fn playbook_line_route(
        &self,
        task_id: &str,
        line_start: Option<&str>,
    ) -> Option<&PlaybookTaskRoute> {
        self.state
            .playbook_task_routes
            .iter()
            .find(|route| route.task_id == task_id && route.line_start.as_deref() == line_start)
    }

    /// Records what an answer of one Task leads to in one commit: `answers` is
    /// the Task's complete answer set, that answer included, `route_move` the
    /// exit it takes, if any, and `actions` what its step does about it.
    /// Answers the move retires and every on-demand finding about the Task go
    /// with it.
    #[allow(clippy::too_many_arguments)]
    pub fn settle_playbook_answer(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
        task_id: &str,
        answers: Vec<PlaybookStepProgress>,
        route_move: Option<PlaybookRouteMove>,
        actions: Vec<PlaybookActionRun>,
        expected_revision: u64,
    ) -> Result<(), StoreError> {
        if expected_revision != self.state.revision {
            return Err(StoreError::RevisionConflict);
        }
        let mut next = self.state.clone();
        super::playbook::replace_task_answers(&mut next, project_id, task_id, &answers)?;
        if let Some(route_move) = route_move {
            apply_route_move(&mut next, task_id, route_move)?;
        }
        super::playbook_action::add_runs(&mut next, actions);
        if let Some(rule) = crate::validation::invalid_state_rule(&next) {
            return Err(StoreError::InvalidState { rule });
        }
        let previous = std::mem::replace(&mut self.state, next);
        self.commit_or_restore(previous)?;
        Ok(())
    }
}

/// Puts `route_move` into effect in `next`. The caller validates and commits.
pub(crate) fn apply_route_move(
    next: &mut CurrentState,
    task_id: &str,
    route_move: PlaybookRouteMove,
) -> Result<(), StoreError> {
    let PlaybookRouteMove {
        route,
        taken,
        retired,
    } = route_move;
    if route.task_id != task_id {
        return Err(StoreError::ConstraintViolation);
    }
    set_route(next, task_id, Some(route));
    let reopened = next
        .playbook_step_progress
        .iter()
        .filter(|answer| answer.task_id == task_id && retired.contains(&answer.milestone_id))
        .filter_map(|answer| answer.reopened(taken.taken_at_epoch_ms))
        .collect::<Vec<_>>();
    next.playbook_step_progress
        .retain(|answer| answer.task_id != task_id || !retired.contains(&answer.milestone_id));
    next.playbook_step_progress.extend(reopened);
    Ok(())
}

/// Replaces one Task's route in its line, or drops the one it has. Without a
/// route nothing says which independent line is meant, and all stay.
pub(crate) fn set_route(next: &mut CurrentState, task_id: &str, route: Option<PlaybookTaskRoute>) {
    if route.is_none() && has_independent_lines(next, task_id) {
        return;
    }
    let line = route.as_ref().and_then(|route| route.line_start.clone());
    next.playbook_task_routes
        .retain(|known| known.task_id != task_id || (route.is_some() && known.line_start != line));
    next.playbook_task_routes.extend(route);
}

pub(crate) fn has_independent_lines(state: &CurrentState, task_id: &str) -> bool {
    state
        .tasks
        .iter()
        .find(|task| task.id == task_id)
        .and_then(|task| {
            state
                .playbook_configurations
                .iter()
                .find(|playbook| playbook.project_id == task.project_id)
        })
        .is_some_and(|playbook| playbook.independent_lines.is_some())
}

/// Every route is valid, belongs to an existing Task, and is that Task's only
/// one in its line.
pub(crate) fn routes_are_invalid(state: &CurrentState) -> bool {
    let routes = &state.playbook_task_routes;
    routes.iter().enumerate().any(|(index, route)| {
        !route.is_valid()
            || !state.tasks.iter().any(|task| task.id == route.task_id)
            || routes[index + 1..]
                .iter()
                .any(|other| other.task_id == route.task_id && other.line_start == route.line_start)
    })
}
