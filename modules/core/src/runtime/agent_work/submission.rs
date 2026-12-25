//! Turning what an agent built into one commit on a new branch and a pull
//! request for it.
//!
//! The daemon does all of it, as the server's GitHub App and nobody else. It
//! names the branch itself, makes sure that nothing has that name, reads the
//! checked change out of the container, and only ever creates the branch:
//! GitHub itself refuses the push when it exists. A pull request that cannot
//! be opened leaves the branch for a person.

use std::path::PathBuf;
use std::sync::Arc;

use termloop_domain::{
    AgentWorkFailure, AgentWorkOrigin, AgentWorkRequest, PlaybookStepAnswer, fold_case,
};
use termloop_gitio::{GitError, ObjectId, PreparedRepository, PushOutcome};
use termloop_providers::{
    GitHubAppConnection, GitHubAppContentsAccess, GitHubAppFailure, GitHubRepository,
    NewPullRequest, OpenedPullRequest,
};

use termloop_invocation::UnbuiltReason;

use crate::runtime::playbook_evaluation::run_container::RunContainer;
use crate::runtime::playbook_fixer::submission::{
    ChangeCommit, ChangeHost, GITHUB_TIMEOUT, PROTECTED_BRANCH, PushedChange, SubmissionFailure,
    github_failure, inert, message_with_trailers, push_refusal, unbuilt_trailer,
};
use crate::signed_in_accounts::SignedInAccounts;

const NAME_MAX_CHARS: usize = 100;

/// GitHub, as new work needs it beside a push. All of it acts as the App or
/// with the owner's stored token.
pub(crate) trait WorkHost: ChangeHost {
    fn may_open_pull_requests(
        &self,
        repository: &GitHubRepository,
    ) -> Result<bool, GitHubAppFailure>;
    fn default_branch(&self, repository: &GitHubRepository) -> Result<String, GitHubAppFailure>;
    fn branch_commit(
        &self,
        repository: &GitHubRepository,
        branch: &str,
    ) -> Result<Option<String>, GitHubAppFailure>;
    fn open_pull_request(
        &self,
        repository: &GitHubRepository,
        pull_request: &NewPullRequest,
    ) -> Result<OpenedPullRequest, GitHubAppFailure>;
    fn find_pull_request(
        &self,
        repository: &GitHubRepository,
        pull_request: &NewPullRequest,
    ) -> Result<Option<OpenedPullRequest>, GitHubAppFailure>;
}

impl WorkHost for GitHubAppConnection {
    fn may_open_pull_requests(
        &self,
        repository: &GitHubRepository,
    ) -> Result<bool, GitHubAppFailure> {
        GitHubAppConnection::may_open_pull_requests(self, repository, GITHUB_TIMEOUT)
    }

    fn default_branch(&self, repository: &GitHubRepository) -> Result<String, GitHubAppFailure> {
        GitHubAppConnection::default_branch(self, repository, GITHUB_TIMEOUT)
    }

    fn branch_commit(
        &self,
        repository: &GitHubRepository,
        branch: &str,
    ) -> Result<Option<String>, GitHubAppFailure> {
        GitHubAppConnection::branch_commit(self, repository, branch, GITHUB_TIMEOUT)
    }

    fn open_pull_request(
        &self,
        repository: &GitHubRepository,
        pull_request: &NewPullRequest,
    ) -> Result<OpenedPullRequest, GitHubAppFailure> {
        GitHubAppConnection::open_pull_request(self, repository, pull_request, GITHUB_TIMEOUT)
    }

    fn find_pull_request(
        &self,
        repository: &GitHubRepository,
        pull_request: &NewPullRequest,
    ) -> Result<Option<OpenedPullRequest>, GitHubAppFailure> {
        GitHubAppConnection::find_pull_request(self, repository, pull_request, GITHUB_TIMEOUT)
    }
}

/// The new branch, and what it must never be.
#[derive(Clone)]
pub(crate) struct WorkDestination {
    pub(crate) host: Arc<dyn WorkHost>,
    pub(crate) repository: GitHubRepository,
    pub(crate) branch: String,
    pub(crate) base_branch: String,
    /// Every branch the Project tracks or names in its configuration.
    pub(crate) kept_branches: Vec<String>,
}

impl WorkDestination {
    /// Whether the branch can still be created, as GitHub stands right now.
    /// Blocking: asks GitHub.
    pub(crate) fn branch_is_free(&self) -> Result<(), WorkRefusal> {
        let unavailable = |failure| {
            WorkRefusal::new(AgentWorkFailure::GithubUnavailable, github_failure(failure))
        };
        let default = self
            .host
            .default_branch(&self.repository)
            .map_err(unavailable)?;
        let branch = fold_case(&self.branch);
        if [&self.base_branch, &default]
            .into_iter()
            .chain(&self.kept_branches)
            .any(|kept| fold_case(kept) == branch)
        {
            return Err(WorkRefusal::branch(
                "The branch for this work is one the Project tracks, and nothing is ever pushed to those",
            ));
        }
        match self
            .host
            .branch_commit(&self.repository, &self.branch)
            .map_err(unavailable)?
        {
            None => {}
            Some(_) => return Err(WorkRefusal::branch(BRANCH_EXISTS)),
        }
        if self
            .host
            .bypasses_protection(&self.repository, &self.branch, false)
            .map_err(unavailable)?
        {
            return Err(WorkRefusal::branch(PROTECTED_BRANCH));
        }
        Ok(())
    }

    /// What the push that should create the branch at `commit` came to.
    /// Blocking: asks GitHub when the push itself does not say.
    pub(crate) fn settle_push(
        &self,
        outcome: Result<PushOutcome, GitError>,
        commit: &str,
    ) -> Result<(), WorkRefusal> {
        match outcome {
            Ok(PushOutcome::Pushed) => Ok(()),
            Ok(
                refused @ (PushOutcome::Unauthorized
                | PushOutcome::Rejected
                | PushOutcome::WorkflowsRefused),
            ) => Err(WorkRefusal::push(push_refusal(
                &*self.host,
                &self.repository,
                refused,
            ))),
            // Whether an unanswered push arrived is only known by looking.
            Ok(PushOutcome::Moved) | Err(_) => {
                match self.host.branch_commit(&self.repository, &self.branch) {
                    Ok(Some(found)) if found == commit => Ok(()),
                    Ok(Some(_)) => Err(WorkRefusal::branch(BRANCH_EXISTS)),
                    Ok(None) => Err(WorkRefusal::new(
                        AgentWorkFailure::PushRefused,
                        SubmissionFailure::again(
                            "The push did not reach GitHub; submit again in a moment",
                        ),
                    )),
                    Err(_) => Err(WorkRefusal::new(
                        AgentWorkFailure::PushUnknown,
                        SubmissionFailure::last(
                            "The push got no answer, so it is not known whether the commit arrived",
                        ),
                    )),
                }
            }
        }
    }

    /// Opens the pull request `wanted` from the branch that stands at
    /// `commit`: its number, or why there is none.
    pub(crate) fn open(&self, wanted: &NewPullRequest, commit: &str) -> Result<u64, &'static str> {
        let mut refusal = "GitHub did not answer whether it opened the pull request";
        // One whose answer got lost is found, never opened twice.
        for _ in 0..2 {
            let opened = match self.host.open_pull_request(&self.repository, wanted) {
                Ok(opened) => Some(opened),
                Err(failure) => {
                    match failure {
                        GitHubAppFailure::Refused => {
                            refusal = "GitHub refused to open the pull request";
                        }
                        GitHubAppFailure::TokenRefused => {
                            refusal = "GitHub refused to open the pull request: the stored access token needs \"Pull requests: Read and write\"";
                        }
                        _ => {}
                    }
                    self.host
                        .find_pull_request(&self.repository, wanted)
                        .ok()
                        .flatten()
                }
            };
            match opened {
                Some(opened) if opened.head_commit == commit => return Ok(opened.number),
                Some(_) => {
                    return Err("Somebody pushed to the branch before its pull request was opened");
                }
                None => {}
            }
        }
        Err(refusal)
    }
}

const BRANCH_EXISTS: &str =
    "The branch for this work already exists on GitHub, so nothing was pushed to it";

/// Why nothing was pushed: for the record, and for the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkRefusal {
    pub(crate) kind: AgentWorkFailure,
    pub(crate) failure: SubmissionFailure,
}

impl WorkRefusal {
    fn new(kind: AgentWorkFailure, failure: SubmissionFailure) -> Self {
        Self { kind, failure }
    }

    fn branch(reason: &str) -> Self {
        Self::new(
            AgentWorkFailure::BranchRefused,
            SubmissionFailure::last(reason),
        )
    }

    fn push(reason: &str) -> Self {
        Self::new(
            AgentWorkFailure::PushRefused,
            SubmissionFailure::last(reason),
        )
    }

    /// The work stopped where nobody can say how far it got.
    pub fn unknown() -> Self {
        Self::new(AgentWorkFailure::PushUnknown, SubmissionFailure::unknown())
    }
}

impl From<SubmissionFailure> for WorkRefusal {
    fn from(failure: SubmissionFailure) -> Self {
        Self::new(AgentWorkFailure::SubmissionRefused, failure)
    }
}

/// The change is on its branch, whatever became of the pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkOutcome {
    pub pushed: PushedChange,
    /// Its number, or why there is none.
    pub(crate) pull_request: Result<u64, &'static str>,
}

/// What a pull request says about where it comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkOrigin {
    pub(crate) work_id: String,
    pub(crate) requested_by: String,
    pub(crate) source: &'static str,
    pub(crate) team_agent: String,
    pub(crate) title: String,
    pub(crate) instructions: String,
    /// The answer that asked for it, when a workflow did.
    pub(crate) answered: Option<AgentWorkOrigin>,
    /// The definition a person approved, when a request did.
    pub(crate) approved: Option<AgentWorkRequest>,
    /// Why it was not built or tested here, if so.
    pub(crate) unbuilt: Option<UnbuiltReason>,
}

/// One submission, ready to run outside the core lock.
pub struct WorkSubmission {
    pub(crate) run_id: String,
    pub(crate) container: Arc<RunContainer>,
    /// The pooled checkout. Only its repository is read, never its files.
    pub(crate) checkout: PathBuf,
    pub(crate) state_directory: PathBuf,
    pub(crate) destination: WorkDestination,
    pub(crate) base_commit: String,
    pub(crate) protected_paths: Vec<String>,
    pub(crate) summary: String,
    pub(crate) origin: WorkOrigin,
    pub(crate) signed_in: SignedInAccounts,
}

impl WorkSubmission {
    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    /// Blocking: the container, Git, and GitHub. Never call it under the core
    /// lock. `may_push` is asked last, right before the push.
    pub fn execute(&self, may_push: impl FnOnce() -> bool) -> Result<WorkOutcome, WorkRefusal> {
        let destination = &self.destination;
        match destination.host.contents_access(&destination.repository) {
            Ok(GitHubAppContentsAccess::Write) => {}
            Ok(_) => {
                return Err(WorkRefusal::push(
                    "The server's GitHub App may not write to this repository any more",
                ));
            }
            Err(failure) => return Err(github_failure(failure).into()),
        }
        destination.branch_is_free()?;
        let author = destination
            .host
            .author(&destination.repository)
            .map_err(github_failure)?;
        let mut trailers = vec![
            ("TermLoop-Team-Agent", self.origin.team_agent.as_str()),
            ("TermLoop-Work", self.origin.work_id.as_str()),
        ];
        trailers.extend(unbuilt_trailer(self.origin.unbuilt));
        let pushed = ChangeCommit {
            container: &self.container,
            checkout: &self.checkout,
            state_directory: &self.state_directory,
            protected_paths: &self.protected_paths,
            base: &self.base_commit,
            signed_in: &self.signed_in,
        }
        .make(
            &author,
            &message_with_trailers("", &self.summary, "Do the requested work", &trailers),
            |repository, commit, pushed| self.push(repository, commit, pushed, may_push),
        )?;
        Ok(WorkOutcome {
            pull_request: self.open_pull_request(&pushed.commit),
            pushed,
        })
    }

    fn push(
        &self,
        repository: &PreparedRepository<'_>,
        commit: &ObjectId,
        pushed: PushedChange,
        may_push: impl FnOnce() -> bool,
    ) -> Result<PushedChange, WorkRefusal> {
        let destination = &self.destination;
        // Everything before took a while: only what GitHub says now counts.
        destination.branch_is_free()?;
        let target = destination
            .host
            .push_target(&destination.repository, &destination.branch)
            .map_err(github_failure)?;
        if !may_push() {
            return Err(WorkRefusal::push(
                "This run ended, or an admin changed its agent or Project, before the push",
            ));
        }
        destination.settle_push(repository.push_new_branch(commit, &target), &pushed.commit)?;
        Ok(pushed)
    }

    fn open_pull_request(&self, commit: &str) -> Result<u64, &'static str> {
        let destination = &self.destination;
        let wanted = NewPullRequest {
            title: pull_request_title(&self.origin),
            body: pull_request_body(&self.origin, &self.summary, &self.base_commit),
            head_branch: destination.branch.clone(),
            base_branch: destination.base_branch.clone(),
        };
        destination.open(&wanted, commit)
    }
}

/// The request's own title, as plain text.
fn pull_request_title(origin: &WorkOrigin) -> String {
    let title = inert(&origin.title, termloop_domain::AGENT_WORK_TITLE_MAX_CHARS);
    let title = if title.is_empty() {
        "Requested work".into()
    } else {
        title
    };
    match &origin.answered {
        Some(answered) => format!("{title} (for #{})", answered.pull_request_number),
        None => title,
    }
}

/// Who asked, through what, and which agent wrote it. What a person or the
/// agent wrote is quoted as text: nobody is mentioned, no issue closed, and
/// no link or image made by it.
fn pull_request_body(origin: &WorkOrigin, summary: &str, base_commit: &str) -> String {
    let body = origin_body(origin, summary, base_commit);
    match origin.unbuilt {
        Some(UnbuiltReason::NotPrepared) => format!(
            "**Not built or tested here.** TermLoop has no environment in which this repository builds, so only the repository's own CI says whether this change works.\n\n{body}"
        ),
        Some(UnbuiltReason::NothingToBuild) => {
            format!("The repository has only documents, so nothing was built or tested.\n\n{body}")
        }
        None => body,
    }
}

fn origin_body(origin: &WorkOrigin, summary: &str, base_commit: &str) -> String {
    if let Some(answered) = &origin.answered {
        return workflow_pull_request_body(origin, answered, summary, base_commit);
    }
    if let Some(approved) = &origin.approved {
        return request_pull_request_body(origin, approved, summary, base_commit);
    }
    let request = format!("{}\n\n{}", origin.title, origin.instructions);
    format!(
        "TermLoop opened this pull request for a request a person made. An agent wrote the change.\n\n\
         - Asked by: {}\n- Asked through: {}\n- Written by the Team agent: {}\n- Started from: {base_commit}\n- Request: {}\n\n\
         What the agent says it changed:\n\n{}\n\nThe request:\n\n{}\n",
        inert(&origin.requested_by, NAME_MAX_CHARS),
        origin.source,
        inert(&origin.team_agent, NAME_MAX_CHARS),
        origin.work_id,
        quoted(summary),
        quoted(&request),
    )
}

/// The definition was checked for what may not be public before anyone saw
/// it. Who asked and who approved stays in the chat.
fn request_pull_request_body(
    origin: &WorkOrigin,
    approved: &AgentWorkRequest,
    summary: &str,
    base_commit: &str,
) -> String {
    let listed = |items: &[String]| {
        items
            .iter()
            .map(|item| format!("- {item}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let mut definition = format!(
        "{}\n\n{}\n\nAcceptance criteria:\n{}",
        approved.title,
        approved.goal,
        listed(&approved.acceptance_criteria)
    );
    if !approved.out_of_scope.is_empty() {
        definition.push_str("\n\nOut of scope:\n");
        definition.push_str(&listed(&approved.out_of_scope));
    }
    if let Some(notes) = &approved.notes {
        definition.push_str("\n\nNotes:\n");
        definition.push_str(notes);
    }
    format!(
        "TermLoop opened this pull request for a request from the team's chat. A person approved its definition; an agent wrote the change, and no person has looked at it yet. TermLoop never merges it.\n\n\
         - Written by the Team agent: {}\n- Started from: {base_commit}\n- Request: {}\n\n\
         What the agent says it changed:\n\n{}\n\nThe approved definition:\n\n{}\n",
        inert(&origin.team_agent, NAME_MAX_CHARS),
        origin.work_id,
        quoted(summary),
        quoted(&definition),
    )
}

/// What everybody may read of work no person asked for just now. The admin's
/// instructions and the step's evidence stay on the server: the second may
/// quote a log.
fn workflow_pull_request_body(
    origin: &WorkOrigin,
    answered: &AgentWorkOrigin,
    summary: &str,
    base_commit: &str,
) -> String {
    let (answer, purpose) = match answered.answer {
        PlaybookStepAnswer::Yes => ("yes", ""),
        PlaybookStepAnswer::No if answered.finds_cause => (
            "no",
            " That pull request waits for this one, so both belong together: do not take one of them further without the other.",
        ),
        PlaybookStepAnswer::No => ("no", ""),
    };
    format!(
        "TermLoop opened this pull request because of #{}: a step of this Project's workflow was answered about it. An agent wrote the change, and no person has looked at it yet. TermLoop never merges it.{purpose}\n\n\
         - Step: {}, answered {answer}\n- Written by the Team agent: {}\n- Started from: {base_commit}\n- Request: {}\n\n\
         What the agent says it changed:\n\n{}\n",
        answered.pull_request_number,
        inert(&answered.milestone_title, NAME_MAX_CHARS),
        inert(&origin.team_agent, NAME_MAX_CHARS),
        origin.work_id,
        quoted(summary),
    )
}

/// `text` in a code block that nothing in it can end.
fn quoted(text: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for character in text.chars() {
        run = if character == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}text\n{}\n{fence}", text.trim())
}

#[cfg(test)]
pub(crate) mod tests;
