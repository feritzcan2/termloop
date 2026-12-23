//! The one library people pick a step's work from. It is a view: what
//! answers a step is a Check, stored and changed as one, and only the Jobs
//! that do something have a record of their own beside the Checks.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use termloop_domain::{
    PLAYBOOK_CHECKS_MAX, PlaybookCheck, PlaybookCheckContent, PlaybookDeterministicCheck,
    PlaybookDeterministicCheckKind, PlaybookJob, PlaybookJobContent,
};

use super::playbook_checks::built_in_checks;
use crate::{CoreError, CoreRuntime, error::display_name, required_string, store_error};

/// A step names the branch itself, so this one is no complete Check.
const REACHED_A_BRANCH: &str = "reached-a-branch";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum JobKind {
    Ask,
    Do,
    Wait,
    Tell,
    /// An agent does something outside TermLoop once a step is answered.
    Act,
    /// An agent opens a pull request of its own once a step is answered.
    PullRequest,
}

/// One Job of any kind, as clients and the workflow assistant see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Job {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) kind: JobKind,
    #[serde(default)]
    pub(crate) built_in: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) question: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) deterministic_check: Option<PlaybookDeterministicCheck>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) instructions: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) team_agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) tools: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) text: Option<String>,
}

/// Where a Job is kept.
enum Kept {
    Check(PlaybookCheck),
    Job(PlaybookJob),
}

impl Job {
    fn new(id: &str, name: &str, kind: JobKind) -> Self {
        Self {
            id: id.to_owned(),
            name: name.to_owned(),
            kind,
            built_in: false,
            question: None,
            deterministic_check: None,
            instructions: None,
            team_agent_id: None,
            tools: None,
            text: None,
        }
    }

    fn of_check(check: &PlaybookCheck) -> Self {
        match &check.content {
            PlaybookCheckContent::Agent { question } => Self {
                question: Some(question.clone()),
                ..Self::new(&check.id, &check.name, JobKind::Ask)
            },
            PlaybookCheckContent::Deterministic {
                deterministic_check,
            } => Self {
                deterministic_check: Some(deterministic_check.clone()),
                ..Self::new(&check.id, &check.name, JobKind::Wait)
            },
        }
    }

    fn of_job(job: &PlaybookJob) -> Self {
        match &job.content {
            PlaybookJobContent::Do {
                instructions,
                team_agent_id,
            } => Self {
                instructions: Some(instructions.clone()),
                team_agent_id: team_agent_id.clone(),
                ..Self::new(&job.id, &job.name, JobKind::Do)
            },
            PlaybookJobContent::Act {
                instructions,
                team_agent_id,
                tools,
            } => Self {
                instructions: Some(instructions.clone()),
                team_agent_id: team_agent_id.clone(),
                tools: Some(tools.clone()),
                ..Self::new(&job.id, &job.name, JobKind::Act)
            },
            PlaybookJobContent::PullRequest {
                instructions,
                team_agent_id,
            } => Self {
                instructions: Some(instructions.clone()),
                team_agent_id: team_agent_id.clone(),
                ..Self::new(&job.id, &job.name, JobKind::PullRequest)
            },
            PlaybookJobContent::Tell { text } => Self {
                text: Some(text.clone()),
                ..Self::new(&job.id, &job.name, JobKind::Tell)
            },
        }
    }

    /// The record it is kept as: complete for its kind, and nothing of
    /// another one.
    fn kept(&self) -> Result<Kept, CoreError> {
        let wrong = |what: &str| CoreError::InvalidParams(format!("Job \"{}\": {what}", self.name));
        let fields = [
            self.question.is_some(),
            self.deterministic_check.is_some(),
            self.instructions.is_some(),
            self.text.is_some(),
            self.tools.is_some(),
        ];
        let expected = match self.kind {
            JobKind::Ask => [true, false, false, false, false],
            JobKind::Wait => [false, true, false, false, false],
            JobKind::Do | JobKind::PullRequest => [false, false, true, false, false],
            JobKind::Tell => [false, false, false, true, false],
            JobKind::Act => [false, false, true, false, true],
        };
        let names_agent = matches!(self.kind, JobKind::Do | JobKind::Act | JobKind::PullRequest);
        if fields != expected || (self.team_agent_id.is_some() && !names_agent) {
            return Err(wrong(
                "an ask Job has only a question, a wait Job only a deterministicCheck, a do or pullRequest Job instructions and optionally teamAgentId, an act Job the same and tools, and a tell Job only a text",
            ));
        }
        let id = self.id.clone();
        let name = display_name("name", &self.name)?.trim().to_owned();
        let text = |value: &Option<String>| {
            value
                .as_deref()
                .unwrap_or_default()
                .replace("\r\n", "\n")
                .trim()
                .to_owned()
        };
        let kept = match self.kind {
            JobKind::Ask => Kept::Check(PlaybookCheck {
                id,
                name,
                content: PlaybookCheckContent::Agent {
                    question: text(&self.question),
                },
            }),
            JobKind::Wait => Kept::Check(PlaybookCheck {
                id,
                name,
                content: PlaybookCheckContent::Deterministic {
                    deterministic_check: self
                        .deterministic_check
                        .clone()
                        .ok_or_else(|| wrong("it names no fact"))?,
                },
            }),
            JobKind::Do => Kept::Job(PlaybookJob {
                id,
                name,
                content: PlaybookJobContent::Do {
                    instructions: text(&self.instructions),
                    team_agent_id: self.team_agent_id.clone(),
                },
            }),
            JobKind::Act => Kept::Job(PlaybookJob {
                id,
                name,
                content: PlaybookJobContent::Act {
                    instructions: text(&self.instructions),
                    team_agent_id: self.team_agent_id.clone(),
                    tools: self.tools.clone().unwrap_or_default(),
                },
            }),
            JobKind::PullRequest => Kept::Job(PlaybookJob {
                id,
                name,
                content: PlaybookJobContent::PullRequest {
                    instructions: text(&self.instructions),
                    team_agent_id: self.team_agent_id.clone(),
                },
            }),
            JobKind::Tell => Kept::Job(PlaybookJob {
                id,
                name,
                content: PlaybookJobContent::Tell {
                    text: text(&self.text),
                },
            }),
        };
        let valid = match &kept {
            Kept::Check(check) => check.is_valid(),
            Kept::Job(job) => job.is_valid(),
        };
        if valid {
            Ok(kept)
        } else {
            Err(wrong(
                "its id must be lower-case letters, digits and -, its name 1 to 80 characters, its text plain and not too long, changeReachedBranch needs a baseBranch, and an act Job 1 to 12 exact tools",
            ))
        }
    }
}

/// In the order people see them: what is asked, done, waited for, and told.
pub(crate) fn built_in_jobs() -> Vec<Job> {
    let instructions = termloop_invocation::built_in_job_instructions();
    let checks = built_in_checks();
    let (asks, waits): (Vec<_>, Vec<_>) = checks
        .iter()
        .map(Job::of_check)
        .partition(|job| job.kind == JobKind::Ask);
    let work = |id: &str, name: &str, instructions: &str| Job {
        instructions: Some(instructions.to_owned()),
        ..Job::new(id, name, JobKind::Do)
    };
    let mut jobs = asks;
    jobs.extend([
        work(
            "write-missing-tests",
            "Write missing tests",
            instructions.write_missing_tests,
        ),
        work(
            "fix-the-problem",
            "Fix the problem",
            instructions.fix_the_problem,
        ),
    ]);
    jobs.push(Job {
        kind: JobKind::PullRequest,
        ..work(
            "open-a-fix-pull-request",
            "Open a fix pull request",
            instructions.open_a_fix_pull_request,
        )
    });
    jobs.extend(waits);
    jobs.extend([
        Job {
            deterministic_check: Some(PlaybookDeterministicCheck {
                kind: PlaybookDeterministicCheckKind::ChangeReachedBranch,
                base_branch: None,
            }),
            ..Job::new(REACHED_A_BRANCH, "Reached a branch", JobKind::Wait)
        },
        Job {
            text: Some("TermLoop: {{step}} was answered {{answer}}.".to_owned()),
            ..Job::new(
                "comment-on-the-pull-request",
                "Comment on the pull request",
                JobKind::Tell,
            )
        },
    ]);
    for job in &mut jobs {
        job.built_in = true;
    }
    jobs
}

impl CoreRuntime {
    /// Built-in Jobs first, then the Project's own.
    pub(crate) fn playbook_jobs(&self, project_id: &str) -> Vec<Job> {
        let mut jobs = built_in_jobs();
        if let Some(library) = self.store.playbook_checks(project_id) {
            jobs.extend(library.checks.iter().map(Job::of_check));
            jobs.extend(library.jobs.iter().map(Job::of_job));
        }
        jobs
    }

    pub(crate) fn playbook_jobs_revision(&self, project_id: &str) -> u64 {
        self.store
            .playbook_checks(project_id)
            .map_or(0, |library| library.revision)
    }

    pub(crate) fn list_playbook_jobs(&self, params: Value) -> Result<Value, CoreError> {
        let project_id = required_string(&params, "projectId")?;
        if !self.project_exists(&project_id) {
            return Err(CoreError::NotFound);
        }
        Ok(json!({
            "revision": self.playbook_jobs_revision(&project_id),
            "jobs": self.playbook_jobs(&project_id),
        }))
    }

    /// Changes the Project's own Jobs. Steps that copied one keep their copy.
    /// Built-in Jobs, and a kind an existing Job does not have, are refused.
    pub(crate) fn change_playbook_jobs(
        &mut self,
        project_id: &str,
        save: &[Job],
        remove: &[String],
    ) -> Result<(), CoreError> {
        for id in remove {
            let job = self.own_job(project_id, id, "deleted")?.ok_or_else(|| {
                CoreError::InvalidParams(format!("removedJobIds: this Project has no Job \"{id}\""))
            })?;
            let revision = self.playbook_jobs_revision(project_id);
            match job.kind {
                JobKind::Ask | JobKind::Wait => self.store.delete_playbook_check(
                    &self.write_authority,
                    project_id,
                    id,
                    revision,
                ),
                JobKind::Do | JobKind::Tell | JobKind::Act | JobKind::PullRequest => self
                    .store
                    .delete_playbook_job(&self.write_authority, project_id, id, revision),
            }
            .map_err(store_error)?;
        }
        for job in save {
            let known = self.own_job(project_id, &job.id, "changed")?;
            if known.as_ref().is_some_and(|known| known.kind != job.kind) {
                return Err(CoreError::InvalidParams(format!(
                    "Job \"{}\": a Job keeps its kind; add another one",
                    job.name
                )));
            }
            let all = self.playbook_jobs(project_id);
            if known.is_none()
                && all.iter().filter(|job| !job.built_in).count() >= PLAYBOOK_CHECKS_MAX
            {
                return Err(CoreError::InvalidParams(format!(
                    "a Project has at most {PLAYBOOK_CHECKS_MAX} Jobs; remove one first"
                )));
            }
            if all.iter().any(|other| {
                other.id != job.id && other.name.to_lowercase() == job.name.trim().to_lowercase()
            }) {
                return Err(CoreError::InvalidParams(format!(
                    "another Job is already named \"{}\"",
                    job.name
                )));
            }
            if let Some(agent) = &job.team_agent_id
                && !self
                    .effective_team_agents()
                    .iter()
                    .any(|known| known.id == *agent)
            {
                return Err(CoreError::InvalidParams(format!(
                    "Job \"{}\": this server has no Team agent \"{agent}\"",
                    job.name
                )));
            }
            let revision = self.playbook_jobs_revision(project_id);
            match job.kept()? {
                Kept::Check(check) => self.store.save_playbook_check(
                    &self.write_authority,
                    project_id,
                    check,
                    revision,
                ),
                Kept::Job(job) => {
                    if let Some(action) = job.agent_action()
                        && let Some(problem) = self.agent_action_problem(&action)
                    {
                        return Err(CoreError::InvalidParams(format!(
                            "Job \"{}\": {problem}",
                            job.name
                        )));
                    }
                    self.store
                        .save_playbook_job(&self.write_authority, project_id, job, revision)
                }
            }
            .map_err(store_error)?;
        }
        Ok(())
    }

    fn own_job(&self, project_id: &str, id: &str, what: &str) -> Result<Option<Job>, CoreError> {
        match self
            .playbook_jobs(project_id)
            .into_iter()
            .find(|job| job.id == id)
        {
            Some(job) if job.built_in => Err(CoreError::InvalidParams(format!(
                "\"{}\" is a built-in Job: it cannot be {what}",
                job.name
            ))),
            job => Ok(job),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_jobs_are_complete_and_distinct() {
        let jobs = built_in_jobs();
        assert_eq!(
            jobs.iter().map(|job| job.name.as_str()).collect::<Vec<_>>(),
            [
                "PR review",
                "Tests cover the change?",
                "Write missing tests",
                "Fix the problem",
                "Open a fix pull request",
                "PR is merged",
                "CI is green",
                "Reached a branch",
                "Comment on the pull request",
            ]
        );
        for job in &jobs {
            // Only the step says which branch it waits for.
            assert_eq!(job.kept().is_ok(), job.id != REACHED_A_BRANCH, "{job:?}");
            assert_eq!(jobs.iter().filter(|other| other.id == job.id).count(), 1);
        }
    }

    #[test]
    fn a_job_has_only_what_its_kind_takes() {
        let mut job = Job::new("mine", "Mine", JobKind::Ask);
        assert!(job.kept().is_err());
        job.question = Some("Docs are updated.".into());
        assert!(job.kept().is_ok());
        job.text = Some("Hello".into());
        assert!(job.kept().is_err());
    }
}
