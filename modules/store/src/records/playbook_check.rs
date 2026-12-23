use termloop_domain::{PlaybookCheck, PlaybookCheckLibrary, PlaybookJob};

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

impl Store {
    /// The Project's own Checks; `None` until one was saved.
    pub fn playbook_checks(&self, project_id: &str) -> Option<&PlaybookCheckLibrary> {
        self.state
            .playbook_check_libraries
            .iter()
            .find(|library| library.project_id == project_id)
    }

    /// Adds the Check, or replaces the one with its id. An unchanged Check
    /// commits nothing. Returns the revision of the Project's Checks.
    pub fn save_playbook_check(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
        check: PlaybookCheck,
        expected_revision: u64,
    ) -> Result<u64, StoreError> {
        self.change_playbook_checks(project_id, expected_revision, |library| {
            let checks = &mut library.checks;
            match checks.iter_mut().find(|saved| saved.id == check.id) {
                Some(saved) => *saved = check,
                None => checks.push(check),
            }
            Ok(())
        })
    }

    pub fn delete_playbook_check(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
        id: &str,
        expected_revision: u64,
    ) -> Result<u64, StoreError> {
        self.change_playbook_checks(project_id, expected_revision, |library| {
            let checks = &mut library.checks;
            let index = checks
                .iter()
                .position(|check| check.id == id)
                .ok_or(StoreError::NotFound)?;
            checks.remove(index);
            Ok(())
        })
    }

    /// The same for a Job that answers no step.
    pub fn save_playbook_job(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
        job: PlaybookJob,
        expected_revision: u64,
    ) -> Result<u64, StoreError> {
        self.change_playbook_checks(project_id, expected_revision, |library| {
            match library.jobs.iter_mut().find(|saved| saved.id == job.id) {
                Some(saved) => *saved = job,
                None => library.jobs.push(job),
            }
            Ok(())
        })
    }

    pub fn delete_playbook_job(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
        id: &str,
        expected_revision: u64,
    ) -> Result<u64, StoreError> {
        self.change_playbook_checks(project_id, expected_revision, |library| {
            let index = library
                .jobs
                .iter()
                .position(|job| job.id == id)
                .ok_or(StoreError::NotFound)?;
            library.jobs.remove(index);
            Ok(())
        })
    }

    fn change_playbook_checks(
        &mut self,
        project_id: &str,
        expected_revision: u64,
        change: impl FnOnce(&mut PlaybookCheckLibrary) -> Result<(), StoreError>,
    ) -> Result<u64, StoreError> {
        if !self
            .state
            .projects
            .iter()
            .any(|project| project.id == project_id)
        {
            return Err(StoreError::NotFound);
        }
        let current = self.playbook_checks(project_id).cloned();
        let mut library = current.clone().unwrap_or_else(|| PlaybookCheckLibrary {
            project_id: project_id.to_owned(),
            revision: 0,
            checks: Vec::new(),
            jobs: Vec::new(),
        });
        if library.revision != expected_revision {
            return Err(StoreError::RevisionConflict);
        }
        change(&mut library)?;
        if current.is_some_and(|current| current == library) {
            return Ok(expected_revision);
        }
        library.revision = library
            .revision
            .checked_add(1)
            .ok_or(StoreError::ConstraintViolation)?;
        if !library.is_valid() {
            return Err(StoreError::ConstraintViolation);
        }
        let revision = library.revision;
        let previous = self.state.clone();
        self.state
            .playbook_check_libraries
            .retain(|known| known.project_id != project_id);
        self.state.playbook_check_libraries.push(library);
        self.commit_or_restore(previous)?;
        Ok(revision)
    }
}

/// Every library is valid, belongs to an existing Project, and is that
/// Project's only one.
pub(crate) fn libraries_are_invalid(state: &CurrentState) -> bool {
    let libraries = &state.playbook_check_libraries;
    libraries.iter().enumerate().any(|(index, library)| {
        !library.is_valid()
            || !state
                .projects
                .iter()
                .any(|project| project.id == library.project_id)
            || libraries[index + 1..]
                .iter()
                .any(|other| other.project_id == library.project_id)
    })
}
