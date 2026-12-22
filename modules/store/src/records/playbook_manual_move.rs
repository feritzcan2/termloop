use termloop_domain::{PlaybookManualMove, PlaybookStepProgress, PlaybookTaskRoute};

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

impl Store {
    /// The last hand-given pipeline move of every Task that has one.
    pub fn playbook_manual_moves(&self) -> &[PlaybookManualMove] {
        &self.state.playbook_manual_moves
    }

    pub fn playbook_manual_move(&self, task_id: &str) -> Option<&PlaybookManualMove> {
        self.state
            .playbook_manual_moves
            .iter()
            .find(|manual_move| manual_move.task_id == task_id)
    }

    /// A person setting one Task's pipeline position by hand: its complete
    /// answer set and its last manual move, which replaces any earlier one,
    /// land in one commit. A re-set of the same position still records who
    /// did it and why, even when no answer changes. `route` replaces the
    /// Task's path; without one the Task has none.
    #[allow(clippy::too_many_arguments)]
    pub fn set_task_playbook_position_by_hand(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
        task_id: &str,
        answers: Vec<PlaybookStepProgress>,
        manual_move: PlaybookManualMove,
        route: Option<PlaybookTaskRoute>,
        expected_revision: u64,
    ) -> Result<Vec<PlaybookStepProgress>, StoreError> {
        if expected_revision != self.state.revision {
            return Err(StoreError::RevisionConflict);
        }
        if manual_move.task_id != task_id || !manual_move.is_valid() {
            return Err(StoreError::ConstraintViolation);
        }
        let mut next = self.state.clone();
        super::playbook::replace_task_answers(&mut next, project_id, task_id, &answers)?;
        match next
            .playbook_manual_moves
            .iter_mut()
            .find(|known| known.task_id == task_id)
        {
            Some(known) => *known = manual_move,
            None => next.playbook_manual_moves.push(manual_move),
        }
        super::playbook_route::set_route(&mut next, task_id, route);
        if crate::validation::validate_current_state(&next).is_err() {
            return Err(StoreError::ConstraintViolation);
        }
        let previous = std::mem::replace(&mut self.state, next);
        self.commit_or_restore(previous)?;
        Ok(answers)
    }
}

/// Every record is valid, belongs to an existing Task, and is that Task's
/// only one.
pub(crate) fn manual_moves_are_invalid(state: &CurrentState) -> bool {
    let moves = &state.playbook_manual_moves;
    moves.iter().enumerate().any(|(index, manual_move)| {
        !manual_move.is_valid()
            || !state
                .tasks
                .iter()
                .any(|task| task.id == manual_move.task_id)
            || moves[index + 1..]
                .iter()
                .any(|other| other.task_id == manual_move.task_id)
    })
}
