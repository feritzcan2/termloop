//! What an agent action does with the repository, one call at a time.
//!
//! The run's token decides which checkout and pull request a call is about.
//! Every rule that depends on them is here: what may be pushed and where to,
//! which pull request may be judged and at which commit. What a call may look
//! like at all is decided below, by `gitio` for Git and `providers` for
//! GitHub. No answer names a credential, a folder of the server, or an
//! address that could hold one.

use std::sync::{Arc, PoisonError};

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use termloop_domain::{
    AGENT_BRANCH_COMMITS_MAX, AGENT_PULL_REQUESTS_MAX, PlaybookAgentPullRequest,
    agent_action_branch, is_protected_path, may_not_be_public,
};
use termloop_gitio::AgentGitCommand;
use termloop_providers::{AgentGitHubAction, AgentGitHubRequest, GitHubAppFailure, NewPullRequest};

use super::repository::{PushedBranch, RepositoryWork, WorkDone};
use super::repository_files;
use crate::runtime::agent_work::submission::WorkDestination;
use crate::runtime::playbook_fixer::may_push_to;
use crate::runtime::playbook_fixer::submission::github_failure;
use crate::session_launch::AgentMcpRole;
use crate::{CoreError, CoreRuntime};

/// What one run may do at most.
const CALLS_MAX: u32 = 300;
const REQUESTS_MAX: u32 = 100;
const WRITES_MAX: u32 = 20;
const READ_LINES: usize = 400;
/// Protected files named in one refusal.
const NAMED_PATHS_MAX: usize = 10;

const OVER: &str = "This run is over, so nothing more is done";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadFile {
    path: String,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteFile {
    path: String,
    content: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EditFile {
    path: String,
    old_text: String,
    new_text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Git {
    arguments: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PushBranch {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GitHub {
    method: String,
    path: String,
    body: Option<Value>,
}

enum Tool {
    Read(ReadFile),
    Write(WriteFile),
    Edit(EditFile),
    Git(Git),
    Push(PushBranch),
    GitHub(GitHub),
}

/// One checked call, ready to run outside the core lock.
pub struct RepositoryToolCall {
    run_id: String,
    work: Arc<RepositoryWork>,
    tool: Tool,
}

pub struct RepositoryToolOutcome {
    run_id: String,
    /// The answer, or in plain words why there is none.
    pub answer: Result<Value, String>,
    opened: Option<PlaybookAgentPullRequest>,
}

fn arguments<T: DeserializeOwned>(arguments: Value) -> Result<T, CoreError> {
    serde_json::from_value(arguments).map_err(|_| CoreError::InvalidParams("arguments".into()))
}

fn tool(name: &str, given: Value) -> Result<Tool, CoreError> {
    Ok(match name {
        "file_read" => Tool::Read(arguments(given)?),
        "file_write" => Tool::Write(arguments(given)?),
        "file_edit" => Tool::Edit(arguments(given)?),
        "git" => Tool::Git(arguments(given)?),
        "push_branch" => Tool::Push(arguments(given)?),
        "github" => Tool::GitHub(arguments(given)?),
        _ => return Err(CoreError::CapabilityDenied),
    })
}

impl CoreRuntime {
    /// Whether the agent of this run works with the repository.
    pub fn outside_action_has_repository(&self, run_id: &str) -> bool {
        self.outside_actions
            .runs
            .get(run_id)
            .is_some_and(|run| run.repository.is_some())
    }

    /// Checks that the call comes from the running agent of a run that has a
    /// checkout and whose time is not over.
    pub fn plan_repository_tool(
        &self,
        token: &str,
        name: &str,
        arguments: Value,
        now: u64,
    ) -> Result<RepositoryToolCall, CoreError> {
        let principal = self.mcp_authorizer.authenticate(token)?;
        let AgentMcpRole::OutsideAction { run_id } = principal.role() else {
            return Err(CoreError::CapabilityDenied);
        };
        let work = self
            .outside_actions
            .runs
            .get(run_id)
            .filter(|run| {
                run.session_id == principal.session_id()
                    && run.runtime_epoch == principal.runtime_epoch()
                    && run.started
                    && now < run.deadline()
                    && self.session_runs(&run.session_id, run.runtime_epoch)
            })
            .and_then(|run| run.repository.clone())
            .ok_or(CoreError::CapabilityDenied)?;
        Ok(RepositoryToolCall {
            run_id: run_id.clone(),
            work,
            tool: tool(name, arguments)?,
        })
    }

    /// Keeps what a call left on GitHub, also when its run ended meanwhile.
    /// Returns whether anything a client shows changed.
    pub fn settle_repository_tool(&mut self, outcome: &RepositoryToolOutcome) -> bool {
        let Some(opened) = &outcome.opened else {
            return false;
        };
        self.store
            .note_agent_pull_request(&self.write_authority, &outcome.run_id, opened.clone())
            .is_ok()
    }
}

impl RepositoryToolCall {
    /// What to settle when the call itself stops unexpectedly.
    pub fn unanswered(&self) -> RepositoryToolOutcome {
        RepositoryToolOutcome {
            run_id: self.run_id.clone(),
            answer: Err("The call stopped unexpectedly, so it is not known what it did".into()),
            opened: None,
        }
    }

    /// Blocking: disk, Git, and GitHub. Never call it under the core lock.
    /// Calls of one run wait for each other.
    pub fn execute(self) -> RepositoryToolOutcome {
        let work = self.work;
        let mut opened = None;
        let mut done = work.done.lock().unwrap_or_else(PoisonError::into_inner);
        done.calls += 1;
        let answer = if !work.is_open() {
            Err(OVER.into())
        } else if done.calls > CALLS_MAX {
            Err("This run made too many calls; report how far it came".into())
        } else {
            let root = work.checkout.work_tree();
            match self.tool {
                Tool::Read(file) => repository_files::read(
                    root,
                    &file.path,
                    file.offset.unwrap_or(1),
                    file.limit.unwrap_or(READ_LINES),
                )
                .map(|(content, more)| json!({ "content": content, "more": more })),
                Tool::Write(file) => repository_files::write(root, &file.path, &file.content)
                    .map(|()| json!({ "status": "written" })),
                Tool::Edit(file) => {
                    repository_files::edit(root, &file.path, &file.old_text, &file.new_text)
                        .map(|()| json!({ "status": "edited" }))
                }
                Tool::Git(git) => work.git(&git.arguments),
                Tool::Push(push) => work.push(&self.run_id, &push.name, &mut done),
                Tool::GitHub(asked) => work.github(&asked, &mut done, &mut opened),
            }
        };
        drop(done);
        RepositoryToolOutcome {
            run_id: self.run_id,
            answer,
            opened,
        }
    }
}

/// What GitHub's silence or refusal means to the agent.
fn unanswered(failure: GitHubAppFailure, writes: bool) -> String {
    let unclear = writes
        && matches!(
            failure,
            GitHubAppFailure::Timeout
                | GitHubAppFailure::Offline
                | GitHubAppFailure::Failed
                | GitHubAppFailure::Malformed
        );
    if unclear {
        "GitHub gave no clear answer, so it may have happened. Read whether it did; never send it twice"
            .into()
    } else {
        github_failure(failure).reason
    }
}

impl RepositoryWork {
    fn git(&self, given: &[String]) -> Result<Value, String> {
        const FAILED: &str = "Git could not be run, or took too long";
        match AgentGitCommand::parse(given, &self.followed)? {
            AgentGitCommand::Local(arguments) => {
                let outcome = self
                    .checkout
                    .run(&arguments)
                    .map_err(|_| FAILED.to_owned())?;
                Ok(json!({
                    "exitCode": outcome.exit_code,
                    "output": outcome.output,
                    "truncated": outcome.truncated,
                }))
            }
            AgentGitCommand::Fetch => {
                let source = self
                    .host
                    .fetch_source(&self.repository)
                    .map_err(|failure| unanswered(failure, false))?;
                let branches = self
                    .checkout
                    .fetch(&source, &self.followed, &[self.number])
                    .map_err(|_| "The branches could not be read from GitHub".to_owned())?;
                Ok(json!({ "exitCode": 0, "branches": branches }))
            }
        }
    }

    fn destination(&self, branch: &str, base: &str) -> WorkDestination {
        WorkDestination {
            host: self.host.clone(),
            repository: self.repository.clone(),
            branch: branch.to_owned(),
            base_branch: base.to_owned(),
            kept_branches: self.followed.clone(),
        }
    }

    /// Counts a write. Nothing is written once the run is over.
    fn may_write(&self, done: &mut WorkDone) -> Result<(), String> {
        if !self.is_open() {
            return Err(OVER.into());
        }
        done.writes += 1;
        if done.writes > WRITES_MAX {
            return Err("This run wrote to GitHub too often; report how far it came".into());
        }
        Ok(())
    }

    /// Creates a branch of its own on GitHub at the current commit.
    fn push(&self, run_id: &str, name: &str, done: &mut WorkDone) -> Result<Value, String> {
        const UNREADABLE: &str = "The current branch could not be read";
        if done.pushed.len() >= AGENT_PULL_REQUESTS_MAX {
            return Err("This run pushed as many branches as it may".into());
        }
        let current = self
            .checkout
            .branch(AGENT_BRANCH_COMMITS_MAX)
            .map_err(|_| UNREADABLE.to_owned())?;
        if current.picking {
            return Err("A cherry-pick is not finished: continue or abort it first".into());
        }
        if current.commits.is_empty() {
            return Err("The current branch adds no commit to the followed branches".into());
        }
        if current.commits.len() > AGENT_BRANCH_COMMITS_MAX {
            return Err(format!(
                "The current branch adds more than {AGENT_BRANCH_COMMITS_MAX} commits"
            ));
        }
        // A protected file may only arrive as people already have it.
        let mut known = self.known.clone();
        known.extend(
            self.followed
                .iter()
                .filter_map(|branch| self.checkout.followed_tip(branch).ok().flatten()),
        );
        let protected = self
            .checkout
            .paths_unlike(&current.head, &known)
            .map_err(|_| UNREADABLE.to_owned())?
            .into_iter()
            .filter(|path| is_protected_path(&self.protected_paths, path))
            .take(NAMED_PATHS_MAX)
            .collect::<Vec<_>>();
        if !protected.is_empty() {
            return Err(format!(
                "These files are protected, and no agent may change what they say: {}",
                protected.join(", ")
            ));
        }
        may_push_to(&*self.host, &self.repository)?;
        let branch = agent_action_branch(run_id, name);
        let destination = self.destination(&branch, &branch_base(&self.followed));
        destination
            .branch_is_free()
            .map_err(|refusal| refusal.failure.reason)?;
        let target = self
            .host
            .push_target(&self.repository, &branch)
            .map_err(|failure| unanswered(failure, false))?;
        self.may_write(done)?;
        let head = current.head.as_hex().to_owned();
        destination
            .settle_push(self.checkout.push_new_branch(&current.head, &target), &head)
            .map_err(|refusal| refusal.failure.reason)?;
        done.pushed.push(PushedBranch {
            name: branch.clone(),
            head: head.clone(),
            commits: current
                .commits
                .iter()
                .map(|commit| commit.as_hex().to_owned())
                .collect(),
        });
        Ok(json!({ "branch": branch, "commit": head }))
    }

    fn github(
        &self,
        asked: &GitHub,
        done: &mut WorkDone,
        opened: &mut Option<PlaybookAgentPullRequest>,
    ) -> Result<Value, String> {
        done.requests += 1;
        if done.requests > REQUESTS_MAX {
            return Err("This run asked GitHub too often; report how far it came".into());
        }
        let mut request = AgentGitHubRequest::parse(
            &self.repository,
            &asked.method,
            &asked.path,
            asked.body.as_ref(),
        )?;
        let action = request.action();
        if action == AgentGitHubAction::Read {
            return self.send(&request, false);
        }
        if request.texts().into_iter().any(may_not_be_public) {
            return Err(
                "A text seems to hold a credential or a private address, and everyone sees it on GitHub"
                    .into(),
            );
        }
        match action {
            AgentGitHubAction::OpenPullRequest => return self.open(&request, done, opened),
            AgentGitHubAction::Review(number) => match self.checked_review(&request, number)? {
                Some(commit) => request = request.pinned_to(&commit),
                None => {
                    return Ok(json!({
                        "status": "alreadyDone",
                        "note": "This server already approved the pull request at this commit",
                    }));
                }
            },
            AgentGitHubAction::EditPullRequest(number) | AgentGitHubAction::Change(number)
                if !self.may_change(number, done) =>
            {
                return Err(format!(
                    "Only pull request {}, the one that was answered, and what this run created itself can be changed here; others can only get a comment",
                    self.number
                ));
            }
            AgentGitHubAction::EditPullRequest(number) if request.has("base") => {
                if !done.opened.contains(&number) {
                    return Err(
                        "Only a pull request this run opened can get another base branch".into(),
                    );
                }
                self.checked_base(&request)?;
            }
            AgentGitHubAction::EditPullRequest(_)
            | AgentGitHubAction::Change(_)
            | AgentGitHubAction::OpenIssue
            | AgentGitHubAction::Comment
            | AgentGitHubAction::Read => {}
        }
        self.may_write(done)?;
        let answer = self.send(&request, true)?;
        if action == AgentGitHubAction::OpenIssue {
            done.issues.extend(opened_issue(&answer));
        }
        Ok(answer)
    }

    /// GitHub numbers issues and pull requests together, so either path can
    /// name somebody else's.
    fn may_change(&self, number: u64, done: &WorkDone) -> bool {
        number == self.number || done.opened.contains(&number) || done.issues.contains(&number)
    }

    fn send(&self, request: &AgentGitHubRequest, writes: bool) -> Result<Value, String> {
        let answer = self
            .host
            .request(&self.repository, request)
            .map_err(|failure| unanswered(failure, writes))?;
        Ok(json!({
            "status": answer.status,
            "body": answer.body,
            "truncated": answer.truncated,
        }))
    }

    fn checked_base(&self, request: &AgentGitHubRequest) -> Result<String, String> {
        request
            .text("base")
            .filter(|base| self.followed.iter().any(|branch| branch == base))
            .map(str::to_owned)
            .ok_or_else(|| {
                format!(
                    "\"base\" is one of the followed branches: {}",
                    self.followed.join(", ")
                )
            })
    }

    /// The commit a review is about. `None` when this server already approved
    /// it. A judgement is only possible about the change that was answered,
    /// at the commit that was answered.
    fn checked_review(
        &self,
        request: &AgentGitHubRequest,
        number: u64,
    ) -> Result<Option<String>, String> {
        let event = request.text("event").unwrap_or_default();
        if !matches!(event, "APPROVE" | "REQUEST_CHANGES" | "COMMENT") {
            return Err("\"event\" is APPROVE, REQUEST_CHANGES or COMMENT".into());
        }
        let judges = event != "COMMENT";
        if judges && number != self.number {
            return Err(format!(
                "Only pull request {}, the one that was answered, can be approved or refused here",
                self.number
            ));
        }
        if event == "APPROVE" && self.wrote_change {
            return Err("This agent wrote the change, so it cannot approve it".into());
        }
        let live = self
            .host
            .pull_request(&self.repository, number)
            .map_err(|failure| unanswered(failure, false))?;
        if number == self.number && live.head_commit != self.head {
            return Err(
                "The pull request has a newer commit than the one that was answered, so it is not reviewed"
                    .into(),
            );
        }
        if judges && !live.open {
            return Err("The pull request is not open any more".into());
        }
        if event == "APPROVE" && self.approved_already(&live.head_commit)? {
            return Ok(None);
        }
        Ok(Some(live.head_commit))
    }

    /// Whether the server's App approved the change at this commit. With an
    /// owner's token its account is not known here; the agent looks itself.
    fn approved_already(&self, head: &str) -> Result<bool, String> {
        let request = AgentGitHubRequest::parse(
            &self.repository,
            "GET",
            &format!("/pulls/{}/reviews?per_page=100", self.number),
            None,
        )?;
        let answer = self
            .host
            .request(&self.repository, &request)
            .map_err(|failure| unanswered(failure, false))?;
        let reviews = serde_json::from_str::<Value>(&answer.body).unwrap_or_default();
        // Only the last judgement of an account counts on GitHub.
        Ok(reviews
            .as_array()
            .into_iter()
            .flatten()
            .rfind(|review| {
                review["user"]
                    .as_str()
                    .is_some_and(|user| user.eq_ignore_ascii_case(&self.author))
                    && review["state"] != "COMMENTED"
            })
            .is_some_and(|review| review["state"] == "APPROVED" && review["commit_id"] == head))
    }

    /// Opens a pull request for a branch this run pushed.
    fn open(
        &self,
        request: &AgentGitHubRequest,
        done: &mut WorkDone,
        opened: &mut Option<PlaybookAgentPullRequest>,
    ) -> Result<Value, String> {
        let head = request.text("head").unwrap_or_default();
        let pushed = done
            .pushed
            .iter()
            .find(|pushed| pushed.name == head)
            .cloned()
            .ok_or("\"head\" is the name of a branch this run pushed with push_branch")?;
        let base = self.checked_base(request)?;
        let title = request.text("title").unwrap_or_default().trim();
        if title.is_empty() {
            return Err("A pull request has a title".into());
        }
        if done.opened.len() >= AGENT_PULL_REQUESTS_MAX {
            return Err("This run opened as many pull requests as it may".into());
        }
        self.may_write(done)?;
        let wanted = NewPullRequest {
            title: title.to_owned(),
            body: request.text("body").unwrap_or_default().to_owned(),
            head_branch: pushed.name.clone(),
            base_branch: base.clone(),
        };
        let number = self
            .destination(&pushed.name, &base)
            .open(&wanted, &pushed.head)?;
        if !done.opened.contains(&number) {
            done.opened.push(number);
        }
        let pull_request = PlaybookAgentPullRequest {
            repository: format!("{}/{}", self.repository.owner, self.repository.name),
            number,
            branch: pushed.name,
            base_branch: base,
            commits: pushed.commits,
        };
        let answer = json!({ "number": number, "url": pull_request.url() });
        *opened = Some(pull_request);
        Ok(answer)
    }
}

/// The issue GitHub says it created. Without a clear answer it counts as
/// somebody else's.
fn opened_issue(answer: &Value) -> Option<u64> {
    (answer["status"] == 201).then_some(())?;
    serde_json::from_str::<Value>(answer["body"].as_str()?)
        .ok()?
        .get("number")?
        .as_u64()
}

/// A push is checked against every followed branch, so any of them will do.
fn branch_base(followed: &[String]) -> String {
    followed.first().cloned().unwrap_or_default()
}
