//! Recognising a change, against real temporary Git repositories. GitHub is a
//! fake that answers from such a repository as GitHub would.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;

use termloop_domain::{
    ChangeProof, ChangePullRequestMatch, ChangePullRequestState, TaskChangePullRequest,
};
use termloop_gitio::{GitRunner, test_support};
use termloop_providers::{
    ChangeCommit, ChangeDiffOf, ChangePullRequestFacts, CommitComparison, FollowedPullRequestState,
    GitHubRepository, MergedPullRequest, ProviderFailure, TrackedBranchMerges,
    change_commit_message,
};

use super::matching::{
    ChangeMatchPlan, ChangePullRequestObservation, FirstChange, ListedPullRequest, Matching,
};
use super::reads::{ChangePullRequestHost, MAX_FACTS_REQUESTS_PER_REFRESH};
use super::releases::{ListedRelease, observe_releases};
use crate::task_source::TaskSourceFailure;
use crate::task_source::pull_request_landing::{FollowedTaskChange, PullRequestLandingHost};

mod applied;

#[derive(Clone)]
struct PullRequest {
    title: String,
    base: String,
    branch: String,
    /// The commit its own commits start after.
    start: String,
    /// Its head when it merged; the branch may go on.
    merged_head: Option<String>,
    /// The merge result and when.
    merged: Option<(String, u64)>,
    closed: bool,
}

/// A repository, and the pull requests its host knows.
pub(super) struct Hosted {
    pub(super) root: PathBuf,
    pub(super) runner: GitRunner,
    pull_requests: RefCell<BTreeMap<u64, PullRequest>>,
    failure: Cell<Option<ProviderFailure>>,
    facts_requests: Cell<usize>,
    diffs: Cell<usize>,
    no_diffs: Cell<bool>,
    no_whole_diffs: Cell<bool>,
    compares: Cell<usize>,
}

const MERGED_AT: u64 = 1_000;

impl Hosted {
    /// `development` and `master` start equal, with two files.
    pub(super) fn new() -> Self {
        let root = std::env::temp_dir().join(format!("termloop-changes-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let runner = GitRunner::discover().unwrap();
        test_support::initialize_repository(&runner, &root).unwrap();
        let hosted = Self {
            root,
            runner,
            pull_requests: RefCell::default(),
            failure: Cell::new(None),
            facts_requests: Cell::new(0),
            diffs: Cell::new(0),
            no_diffs: Cell::new(false),
            no_whole_diffs: Cell::new(false),
            compares: Cell::new(0),
        };
        hosted.write("pay.txt", &lines(&[]));
        hosted.write("tax.txt", &lines(&[]));
        hosted.git(&["add", "."]);
        hosted.git(&["commit", "-m", "base"]);
        hosted.git(&["branch", "development"]);
        hosted.git(&["branch", "master"]);
        hosted
    }

    pub(super) fn git(&self, args: &[&str]) -> String {
        self.try_git(args)
            .unwrap_or_else(|| panic!("git {args:?} failed"))
    }

    fn try_git(&self, args: &[&str]) -> Option<String> {
        let out = test_support::git(&self.runner, &self.root, args).ok()?;
        Some(String::from_utf8(out).unwrap().trim_end().to_owned())
    }

    fn write(&self, file: &str, content: &str) {
        std::fs::write(self.root.join(file), content).unwrap();
    }

    pub(super) fn commit(&self, file: &str, changed: &[(usize, &str)], message: &str) -> String {
        self.write(file, &lines(changed));
        self.git(&["add", "."]);
        self.git(&["commit", "-m", message]);
        self.oid("HEAD")
    }

    pub(super) fn oid(&self, of: &str) -> String {
        self.git(&["rev-parse", of])
    }

    /// Every merged pull request, for a test that lists them itself.
    pub(super) fn merged_into(&self, base: &str) -> Vec<MergedPullRequest> {
        self.merges(&repository(), &[], &[])
            .unwrap()
            .merged
            .into_iter()
            .filter(|merged| merged.base_branch == base)
            .collect()
    }

    /// Opens a pull request whose commits `work` makes on its new branch.
    pub(super) fn open(
        &self,
        number: u64,
        base: &str,
        branch: &str,
        title: &str,
        work: impl FnOnce(&Self),
    ) {
        self.git(&["checkout", "-b", branch, base]);
        work(self);
        self.pull_requests.borrow_mut().insert(
            number,
            PullRequest {
                title: title.into(),
                base: base.into(),
                branch: branch.into(),
                start: self.oid(base),
                merged_head: None,
                merged: None,
                closed: false,
            },
        );
    }

    /// Opens a pull request from a branch that exists, at its commit now.
    pub(super) fn release(&self, number: u64, from: &str, to: &str) {
        let start = self.git(&["merge-base", from, to]);
        self.pull_requests.borrow_mut().insert(
            number,
            PullRequest {
                title: "Release".into(),
                base: to.into(),
                branch: from.into(),
                start,
                merged_head: None,
                merged: None,
                closed: false,
            },
        );
    }

    /// The branch of `known`, in another pull request.
    pub(super) fn reopen(&self, number: u64, known: u64, to: &str) {
        let branch = self.pull_requests.borrow()[&known].branch.clone();
        self.release(number, &branch, to);
    }

    fn head(&self, number: u64) -> String {
        let pull_request = self.pull_requests.borrow()[&number].clone();
        pull_request
            .merged_head
            .unwrap_or_else(|| self.oid(&pull_request.branch))
    }

    fn commits(&self, number: u64) -> Vec<String> {
        let start = self.pull_requests.borrow()[&number].start.clone();
        let range = format!("{start}..{}", self.head(number));
        self.git(&["rev-list", "--reverse", &range])
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// `how` is one of GitHub's three merge buttons.
    pub(super) fn merge(&self, number: u64, how: &str) -> String {
        let pull_request = self.pull_requests.borrow()[&number].clone();
        self.git(&["checkout", &pull_request.base]);
        match how {
            "merge" => {
                self.git(&["merge", "--no-ff", "-m", "Merge", &pull_request.branch]);
            }
            "squash" => {
                self.git(&["merge", "--squash", &pull_request.branch]);
                self.git(&["commit", "-m", &pull_request.title]);
            }
            "rebase" => {
                for commit in self.commits(number) {
                    self.git(&["cherry-pick", &commit]);
                }
            }
            other => panic!("{other}"),
        }
        let merged = self.oid("HEAD");
        let head = self.head(number);
        let mut known = self.pull_requests.borrow_mut();
        let it = known.get_mut(&number).unwrap();
        it.merged_head = Some(head);
        it.merged = Some((merged.clone(), MERGED_AT + number));
        merged
    }

    pub(super) fn pick(&self, commits: &[&str], trailer: bool) {
        let mut args = vec!["cherry-pick"];
        args.extend(trailer.then_some("-x"));
        args.extend(commits);
        self.git(&args);
    }

    /// Cherry-picks one that conflicts and settles it as `content`.
    pub(super) fn pick_resolving(&self, commit: &str, trailer: bool, changed: &[(usize, &str)]) {
        let mut args = vec!["cherry-pick"];
        args.extend(trailer.then_some("-x"));
        args.push(commit);
        assert!(self.try_git(&args).is_none(), "it must conflict");
        self.write("pay.txt", &lines(changed));
        self.git(&["add", "."]);
        self.git(&["cherry-pick", "--continue"]);
    }

    fn described(&self, args: &[&str]) -> Vec<ChangeCommit> {
        let mut log = vec!["log", "--format=%H%x1f%P%x1f%aI%x1f%B%x1e"];
        log.extend(args);
        self.git(&log)
            .split('\x1e')
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(|entry| {
                let fields = entry.splitn(4, '\x1f').collect::<Vec<_>>();
                let (headline, picked_from, reverts) = change_commit_message(fields[3]);
                ChangeCommit {
                    oid: fields[0].into(),
                    parent_count: fields[1].split_whitespace().count() as u64,
                    authored_at: fields[2].into(),
                    headline,
                    picked_from,
                    reverts,
                }
            })
            .collect()
    }

    pub(super) fn describe(&self, number: u64) -> Option<ChangePullRequestFacts> {
        let pull_request = self.pull_requests.borrow().get(&number)?.clone();
        let head = self.head(number);
        let numstat = self.git(&["diff", "--numstat", &pull_request.start, &head]);
        let sizes = numstat
            .lines()
            .map(|line| {
                let mut fields = line.split('\t');
                let mut next = || fields.next().unwrap().parse::<u64>().unwrap();
                (next(), next())
            })
            .collect::<Vec<_>>();
        Some(ChangePullRequestFacts {
            number,
            title: pull_request.title,
            base_branch: pull_request.base,
            head_branch: pull_request.branch,
            additions: sizes.iter().map(|size| size.0).sum(),
            deletions: sizes.iter().map(|size| size.1).sum(),
            changed_files: sizes.len() as u64,
            commits: self.described(&["--reverse", &format!("{}..{head}", pull_request.start)]),
            head_oid: head,
            all_commits_read: true,
            merged: pull_request
                .merged
                .map(|(merged, _)| self.described(&["--first-parent", "-n", "20", &merged]))
                .unwrap_or_default(),
        })
    }

    fn plan(&self, firsts: &[(&str, u64)]) -> ChangeMatchPlan {
        ChangeMatchPlan {
            settled_numbers: firsts.iter().map(|(_, number)| *number).collect(),
            firsts: firsts
                .iter()
                .map(|(task_id, number)| self.first(Some(task_id), *number))
                .collect(),
            ..Default::default()
        }
    }

    fn first(&self, task_id: Option<&str>, number: u64) -> FirstChange {
        FirstChange {
            task_id: task_id.map(str::to_owned),
            number,
            head_oid: Some(self.head(number)),
            merged: self.pull_requests.borrow()[&number].merged.is_some(),
        }
    }

    /// One refresh, which lists every open pull request.
    fn observe(&self, plan: &ChangeMatchPlan) -> ChangePullRequestObservation {
        let listed = self
            .pull_requests
            .borrow()
            .iter()
            .filter(|(_, it)| it.merged.is_none() && !it.closed)
            .map(|(number, it)| ListedPullRequest {
                number: *number,
                base_branch: it.base.clone(),
                head_oid: self.oid(&it.branch),
            })
            .collect::<Vec<_>>();
        let patch_id = |diff| {
            self.runner
                .stable_patch_id(&self.root, diff)
                .map_err(|_| ProviderFailure::ProviderUnavailable)
        };
        Matching {
            host: self,
            repository: &repository(),
            tracked_branches: &["development".into(), "master".into()],
            patch_id: &patch_id,
            rotation: 0,
        }
        .observe(plan, &listed)
    }

    /// The one record a refresh finds for the one Task.
    fn only_match(&self, first: u64) -> TaskChangePullRequest {
        let observation = self.observe(&self.plan(&[("task", first)]));
        assert_eq!(observation.failure, None);
        assert!(observation.undecided.is_empty());
        let [record] = &observation.pull_requests[..] else {
            panic!("one match: {observation:?}");
        };
        assert_eq!(record.task_id, "task");
        assert_eq!(record.target_branch, "master");
        record.clone()
    }
}

impl Drop for Hosted {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl PullRequestLandingHost for Hosted {
    fn merges(
        &self,
        _repository: &GitHubRepository,
        _base_branches: &[String],
        numbers: &[u64],
    ) -> Result<TrackedBranchMerges, ProviderFailure> {
        if let Some(failure) = self.failure.get() {
            return Err(failure);
        }
        let merged = |number: u64, it: &PullRequest| {
            let (merge_commit_oid, merged_at_epoch_ms) = it.merged.clone()?;
            Some(MergedPullRequest {
                number,
                base_branch: it.base.clone(),
                head_branch: it.branch.clone(),
                cross_repository: false,
                head_repository: "acme/widgets".into(),
                merge_commit_oid,
                head_oid: it.merged_head.clone()?,
                merged_at_epoch_ms,
                opened_by: None,
            })
        };
        let known = self.pull_requests.borrow();
        Ok(TrackedBranchMerges {
            merged: known
                .iter()
                .filter_map(|(number, it)| merged(*number, it))
                .collect(),
            followed: numbers
                .iter()
                .map(|number| {
                    let it = &known[number];
                    let state = match merged(*number, it) {
                        Some(merged) => FollowedPullRequestState::Merged(merged),
                        None if it.closed => FollowedPullRequestState::ClosedUnmerged,
                        None => FollowedPullRequestState::Open,
                    };
                    (*number, state)
                })
                .collect(),
        })
    }

    fn compare(
        &self,
        _repository: &GitHubRepository,
        base: &str,
        head: &str,
    ) -> Result<CommitComparison, ProviderFailure> {
        self.compares.set(self.compares.get() + 1);
        if let Some(failure) = self.failure.get() {
            return Err(failure);
        }
        let contained = self
            .try_git(&["merge-base", "--is-ancestor", base, head])
            .is_some();
        Ok(if contained {
            CommitComparison::Ahead
        } else {
            CommitComparison::Diverged
        })
    }
}

impl ChangePullRequestHost for Hosted {
    fn facts(
        &self,
        _repository: &GitHubRepository,
        numbers: &[u64],
    ) -> Result<Vec<Option<ChangePullRequestFacts>>, ProviderFailure> {
        self.facts_requests.set(self.facts_requests.get() + 1);
        match self.failure.get() {
            Some(failure) => Err(failure),
            None => Ok(numbers
                .iter()
                .map(|number| self.describe(*number))
                .collect()),
        }
    }

    fn diff(
        &self,
        _repository: &GitHubRepository,
        of: &ChangeDiffOf,
    ) -> Result<Option<Vec<u8>>, ProviderFailure> {
        self.diffs.set(self.diffs.get() + 1);
        if let Some(failure) = self.failure.get() {
            return Err(failure);
        }
        if self.no_diffs.get()
            || (self.no_whole_diffs.get() && matches!(of, ChangeDiffOf::PullRequest(_)))
        {
            return Ok(None);
        }
        let diff = match of {
            ChangeDiffOf::PullRequest(number) => {
                let start = self.pull_requests.borrow()[number].start.clone();
                self.git(&["diff", &start, &self.head(*number)])
            }
            ChangeDiffOf::Commit(oid) => self.git(&["show", "--format=", oid]),
        };
        Ok(Some(format!("{diff}\n").into_bytes()))
    }
}

pub(super) fn repository() -> GitHubRepository {
    GitHubRepository {
        owner: "acme".into(),
        name: "widgets".into(),
    }
}

/// Forty lines, with some of them changed.
fn lines(changed: &[(usize, &str)]) -> String {
    (0..40)
        .map(|at| {
            let text = changed
                .iter()
                .find(|(line, _)| *line == at)
                .map_or_else(|| format!("line {at}"), |(_, text)| (*text).to_owned());
            format!("{text}\n")
        })
        .collect()
}

fn proves(record: &TaskChangePullRequest) -> (ChangePullRequestMatch, bool) {
    (record.matched_by, record.whole_change)
}

/// Pull request 1 to `development`: one commit in each file.
fn two_commit_change(hosted: &Hosted) {
    hosted.open(1, "development", "feature/pay-79", "Round amounts", |git| {
        git.commit("pay.txt", &[(5, "rounded")], "Round amounts");
        git.commit("tax.txt", &[(7, "taxed")], "Round taxes");
    });
}

#[test]
fn a_cherry_pick_trailer_is_followed_through_every_kind_of_merge() {
    for how in ["merge", "squash", "rebase"] {
        let hosted = Hosted::new();
        two_commit_change(&hosted);
        // The branches have gone apart elsewhere in the files.
        hosted.git(&["checkout", "development"]);
        hosted.commit("pay.txt", &[(30, "newer")], "Something else");
        let merged = hosted.merge(1, how);
        let picks = match how {
            "squash" => vec![merged],
            "rebase" => vec![hosted.oid("development~1"), merged],
            _ => hosted.commits(1),
        };
        // The name says nothing about the ticket.
        hosted.open(2, "master", "to-master", "Bring it over", |git| {
            git.pick(&picks.iter().map(String::as_str).collect::<Vec<_>>(), true);
        });
        let record = hosted.only_match(1);
        assert_eq!(
            proves(&record),
            (ChangePullRequestMatch::Trailer, true),
            "{how}"
        );
        assert_eq!(record.state, ChangePullRequestState::Open);
        assert_eq!(record.matched_first_head_oid, hosted.head(1));
        // Identical code, which costs diffs but no agent.
        assert!(hosted.diffs.get() > 0, "{how}");
    }
}

#[test]
fn a_whole_merge_may_be_picked_by_naming_its_merge_commit() {
    let hosted = Hosted::new();
    two_commit_change(&hosted);
    let merged = hosted.merge(1, "merge");
    hosted.open(2, "master", "to-master", "Bring it over", |git| {
        git.git(&["cherry-pick", "-x", "-m", "1", &merged]);
    });
    assert_eq!(
        proves(&hosted.only_match(1)),
        (ChangePullRequestMatch::Trailer, true)
    );
}

#[test]
fn the_same_code_is_recognised_without_a_trailer_or_a_ticket() {
    for how in ["merge", "squash", "rebase"] {
        let hosted = Hosted::new();
        two_commit_change(&hosted);
        hosted.git(&["checkout", "master"]);
        hosted.commit("tax.txt", &[(30, "older")], "Only on master");
        let merged = hosted.merge(1, how);
        let picks = match how {
            "squash" => vec![merged],
            _ => hosted.commits(1),
        };
        hosted.open(2, "master", "to-master", "Bring it over", |git| {
            git.pick(&picks.iter().map(String::as_str).collect::<Vec<_>>(), false);
        });
        assert_eq!(
            proves(&hosted.only_match(1)),
            (ChangePullRequestMatch::SameCode, true),
            "{how}"
        );
    }
}

#[test]
fn a_cherry_pick_with_a_resolved_conflict_is_never_proven_by_its_trailer() {
    for trailer in [false, true] {
        let hosted = Hosted::new();
        hosted.open(1, "development", "feature/pay-79", "Round amounts", |git| {
            git.commit("pay.txt", &[(5, "rounded")], "Round amounts");
        });
        hosted.git(&["checkout", "master"]);
        hosted.commit("pay.txt", &[(4, "older"), (5, "other")], "Only on master");
        let commit = hosted.merge(1, "squash");
        hosted.open(2, "master", "pick/PAY_79", "Bring it over", |git| {
            git.pick_resolving(&commit, trailer, &[(4, "older"), (5, "other rounded")]);
        });
        let expected = if trailer {
            ChangePullRequestMatch::Trailer
        } else {
            ChangePullRequestMatch::Ticket
        };
        let record = hosted.only_match(1);
        assert_eq!(proves(&record), (expected, false));
        assert_eq!(
            record.proof(Some(&hosted.head(1))),
            ChangeProof::NeedsComparison
        );
    }
}

#[test]
fn a_partial_cherry_pick_joins_but_proves_nothing() {
    for trailer in [false, true] {
        let hosted = Hosted::new();
        two_commit_change(&hosted);
        hosted.merge(1, "merge");
        let first = hosted.commits(1)[0].clone();
        hosted.open(2, "master", "master-pick", "PAY-79 to master", |git| {
            git.pick(&[&first], trailer);
        });
        let expected = if trailer {
            ChangePullRequestMatch::Trailer
        } else {
            ChangePullRequestMatch::Ticket
        };
        assert_eq!(proves(&hosted.only_match(1)), (expected, false));
    }
}

#[test]
fn one_pull_request_may_bring_the_changes_of_several_tasks() {
    let hosted = Hosted::new();
    hosted.open(1, "development", "pay-79", "Amounts", |git| {
        git.commit("pay.txt", &[(5, "rounded")], "Round amounts");
    });
    hosted.open(2, "development", "tax-3", "Taxes", |git| {
        git.commit("tax.txt", &[(7, "taxed")], "Round taxes");
    });
    let (one, two) = (hosted.head(1), hosted.head(2));
    hosted.merge(1, "merge");
    hosted.merge(2, "merge");
    hosted.open(3, "master", "both", "Both", |git| {
        git.pick(&[&one, &two], true)
    });
    let observation = hosted.observe(&hosted.plan(&[("one", 1), ("two", 2)]));
    let joined = observation
        .pull_requests
        .iter()
        .map(|record| (record.task_id.as_str(), record.number, proves(record)))
        .collect::<BTreeSet<_>>();
    let whole = (ChangePullRequestMatch::Trailer, true);
    assert_eq!(
        joined,
        BTreeSet::from([("one", 3, whole), ("two", 3, whole)])
    );
}

#[test]
fn one_changed_pick_among_several_changes_leaves_them_all_to_the_comparison() {
    let hosted = Hosted::new();
    hosted.open(1, "development", "pay-79", "Amounts", |git| {
        git.commit("pay.txt", &[(5, "rounded")], "Round amounts");
    });
    hosted.open(2, "development", "tax-3", "Taxes", |git| {
        git.commit("tax.txt", &[(7, "taxed")], "Round taxes");
    });
    let (one, two) = (hosted.head(1), hosted.head(2));
    hosted.git(&["checkout", "master"]);
    hosted.commit("pay.txt", &[(5, "other")], "Only on master");
    hosted.open(3, "master", "both", "Both", |git| {
        git.pick(&[&two], true);
        git.pick_resolving(&one, true, &[(5, "other rounded")]);
    });
    let observation = hosted.observe(&hosted.plan(&[("one", 1), ("two", 2)]));
    assert_eq!(observation.pull_requests.len(), 2);
    for record in &observation.pull_requests {
        assert_eq!(proves(record), (ChangePullRequestMatch::Trailer, false));
    }
}

#[test]
fn several_commits_picked_into_one_are_the_same_code() {
    for resolved in [false, true] {
        let hosted = Hosted::new();
        two_commit_change(&hosted);
        let commits = hosted.commits(1);
        let message = format!(
            "Both at once\n\n(cherry picked from commit {})\n(cherry picked from commit {})",
            commits[0], commits[1]
        );
        hosted.open(2, "master", "to-master", "Bring it over", |git| {
            git.git(&["cherry-pick", "-n", &commits[0], &commits[1]]);
            if resolved {
                git.write("tax.txt", &lines(&[]));
                git.git(&["add", "."]);
            }
            git.git(&["commit", "-m", &message]);
        });
        // Its trailers name both, whether or not both are in it.
        assert_eq!(
            proves(&hosted.only_match(1)),
            (ChangePullRequestMatch::Trailer, !resolved)
        );
    }
}

#[test]
fn a_trailer_written_by_hand_on_other_code_proves_nothing() {
    let hosted = Hosted::new();
    hosted.open(1, "development", "feature/pay-79", "Round amounts", |git| {
        git.commit("pay.txt", &[(5, "rounded")], "Round amounts");
    });
    let named = hosted.head(1);
    hosted.open(2, "master", "to-master", "Bring it over", |git| {
        // As large as the change, under its name, and something else.
        let message = format!("Round amounts\n\n(cherry picked from commit {named})");
        git.commit("pay.txt", &[(5, "stolen")], &message);
    });
    let record = hosted.only_match(1);
    assert_eq!(proves(&record), (ChangePullRequestMatch::Trailer, false));
    assert_eq!(record.proof(Some(&named)), ChangeProof::NeedsComparison);
}

#[test]
fn a_clean_pick_whose_code_cannot_be_read_is_not_taken_for_the_same() {
    let hosted = Hosted::new();
    hosted.open(1, "development", "feature/pay-79", "Round amounts", |git| {
        git.commit("pay.txt", &[(5, "rounded")], "Round amounts");
    });
    let commit = hosted.head(1);
    hosted.open(2, "master", "to-master", "Bring it over", |git| {
        git.pick(&[&commit], true);
    });
    // The host has no diff to send, as for one over its limits.
    hosted.no_diffs.set(true);
    let record = hosted.only_match(1);
    assert_eq!(proves(&record), (ChangePullRequestMatch::Trailer, false));
    assert_eq!(record.proof(Some(&commit)), ChangeProof::NeedsComparison);
}

#[test]
fn renamed_picks_of_one_ticket_are_still_the_same_code() {
    let hosted = Hosted::new();
    two_commit_change(&hosted);
    let commits = hosted.commits(1);
    hosted.open(2, "master", "PAY-79-master", "Bring it over", |git| {
        for commit in &commits {
            git.pick(&[commit], false);
            git.git(&["commit", "--amend", "-m", "Another name"]);
        }
    });
    // Only the commits one by one can tell.
    hosted.no_whole_diffs.set(true);
    assert_eq!(
        proves(&hosted.only_match(1)),
        (ChangePullRequestMatch::SameCode, true)
    );
}

/// Two changes of one ticket on `development`.
fn two_changes_of_one_ticket(hosted: &Hosted) {
    hosted.open(1, "development", "pay-79-a", "Amounts", |git| {
        git.commit("pay.txt", &[(5, "rounded")], "Round amounts");
    });
    hosted.open(2, "development", "pay-79-b", "Taxes", |git| {
        git.commit("tax.txt", &[(7, "taxed")], "Round taxes");
    });
}

#[test]
fn code_decides_between_changes_of_one_ticket_and_a_ticket_alone_never_does() {
    let hosted = Hosted::new();
    two_changes_of_one_ticket(&hosted);
    let two = hosted.head(2);
    hosted.open(3, "master", "PAY-79-master", "Bring it over", |git| {
        git.pick(&[&two], false);
    });
    hosted.open(4, "master", "pay-79-other", "Something of it", |git| {
        git.commit("pay.txt", &[(20, "different")], "Different");
    });
    let observation = hosted.observe(&hosted.plan(&[("one", 1), ("two", 2)]));
    // 3 is the second change by its code. With that one taken, 4 can only be
    // the first, and says so by its ticket alone.
    let joined = observation
        .pull_requests
        .iter()
        .map(|record| (record.task_id.as_str(), record.number, proves(record)))
        .collect::<BTreeSet<_>>();
    assert_eq!(
        joined,
        BTreeSet::from([
            ("two", 3, (ChangePullRequestMatch::SameCode, true)),
            ("one", 4, (ChangePullRequestMatch::Ticket, false)),
        ])
    );
}

#[test]
fn a_ticket_of_several_tasks_joins_none_and_names_them() {
    let hosted = Hosted::new();
    two_changes_of_one_ticket(&hosted);
    hosted.open(3, "master", "PAY-79-master", "Different", |git| {
        git.commit("pay.txt", &[(20, "different")], "Different");
    });
    let observation = hosted.observe(&hosted.plan(&[("one", 1), ("two", 2)]));
    assert!(observation.pull_requests.is_empty());
    let [(3, head, tasks)] = &observation.unmatched[..] else {
        panic!("{observation:?}");
    };
    assert_eq!(*head, hosted.head(3));
    assert_eq!(
        tasks.iter().map(String::as_str).collect::<HashSet<_>>(),
        HashSet::from(["one", "two"])
    );
    assert!(observation.undecided.is_empty());
}

#[test]
fn a_pull_request_of_nobodys_change_is_left_to_the_ordinary_import() {
    let hosted = Hosted::new();
    two_commit_change(&hosted);
    hosted.open(2, "master", "feature/utf-8", "Hotfix UTF-8", |git| {
        git.commit("pay.txt", &[(20, "hotfix")], "Hotfix");
    });
    // One that takes the change back names its ticket too.
    hosted.open(
        3,
        "master",
        "revert-1-feature/pay-79",
        "Revert \"Round\"",
        |git| {
            git.commit("tax.txt", &[(21, "back")], "Revert \"Round\"");
        },
    );
    let observation = hosted.observe(&hosted.plan(&[("task", 1)]));
    assert_eq!(observation, ChangePullRequestObservation::default());
}

#[test]
fn a_change_without_its_task_holds_its_second_pull_request_until_the_task_exists() {
    let hosted = Hosted::new();
    two_commit_change(&hosted);
    let commits = hosted.commits(1);
    hosted.open(2, "master", "to-master", "Bring it over", |git| {
        git.pick(
            &commits.iter().map(String::as_str).collect::<Vec<_>>(),
            true,
        );
    });
    let observation = hosted.observe(&ChangeMatchPlan::default());
    assert!(observation.pull_requests.is_empty());
    assert_eq!(observation.undecided, HashSet::from([2]));
    // Neither has merged, and it joins all the same.
    assert!(hosted.only_match(1).whole_change);
}

#[test]
fn a_failed_read_records_nothing_and_is_asked_again() {
    let hosted = Hosted::new();
    two_commit_change(&hosted);
    let commits = hosted.commits(1);
    hosted.open(2, "master", "to-master", "Bring it over", |git| {
        git.pick(
            &commits.iter().map(String::as_str).collect::<Vec<_>>(),
            false,
        );
    });
    hosted.failure.set(Some(ProviderFailure::RateLimited));
    let observation = hosted.observe(&hosted.plan(&[("task", 1)]));
    assert!(observation.pull_requests.is_empty() && observation.unmatched.is_empty());
    assert_eq!(observation.undecided, HashSet::from([2]));
    assert_eq!(observation.failure, Some(TaskSourceFailure::RateLimited));
    // Nothing more was asked once it said so.
    assert_eq!(hosted.facts_requests.get(), 1);
    hosted.failure.set(None);
    assert!(hosted.only_match(1).whole_change);
}

#[test]
fn a_known_match_is_neither_reported_nor_read_again() {
    let hosted = Hosted::new();
    two_commit_change(&hosted);
    let commits = hosted.commits(1);
    hosted.open(2, "master", "to-master", "Bring it over", |git| {
        git.pick(
            &commits.iter().map(String::as_str).collect::<Vec<_>>(),
            false,
        );
    });
    let mut plan = hosted.plan(&[("task", 1)]);
    plan.known = hosted.observe(&plan).pull_requests;
    let asked = (hosted.facts_requests.get(), hosted.diffs.get());
    assert_eq!(
        hosted.observe(&plan),
        ChangePullRequestObservation::default()
    );
    assert_eq!((hosted.facts_requests.get(), hosted.diffs.get()), asked);
    // After a restart the cache is empty; what is recorded is enough.
    plan.cache = Default::default();
    assert_eq!(
        hosted.observe(&plan),
        ChangePullRequestObservation::default()
    );
    assert_eq!((hosted.facts_requests.get(), hosted.diffs.get()), asked);
}

#[test]
fn a_new_commit_takes_the_proof_away() {
    let hosted = Hosted::new();
    two_commit_change(&hosted);
    let commits = hosted.commits(1);
    hosted.open(2, "master", "to-master", "Bring it over", |git| {
        git.pick(
            &commits.iter().map(String::as_str).collect::<Vec<_>>(),
            false,
        );
    });
    let mut plan = hosted.plan(&[("task", 1)]);
    plan.known = hosted.observe(&plan).pull_requests;
    hosted.git(&["checkout", "to-master"]);
    let head = hosted.commit("pay.txt", &[(5, "rounded"), (6, "more")], "And more");
    let [record] = &hosted.observe(&plan).pull_requests[..] else {
        panic!("the record changed");
    };
    assert_eq!((&record.head_oid, &record.matched_head_oid), (&head, &head));
    assert!(!record.whole_change);
}

#[test]
fn a_merged_closed_or_reverted_second_pull_request_is_followed() {
    let hosted = Hosted::new();
    two_commit_change(&hosted);
    let commits = hosted.commits(1);
    let picks = commits.iter().map(String::as_str).collect::<Vec<_>>();
    hosted.open(2, "master", "to-master", "Bring it over", |git| {
        git.pick(&picks, true)
    });
    let mut plan = hosted.plan(&[("task", 1)]);
    plan.known = hosted.observe(&plan).pull_requests;

    let update = |hosted: &Hosted| hosted.observe(&plan).pull_requests[0].clone();
    hosted
        .pull_requests
        .borrow_mut()
        .get_mut(&2)
        .unwrap()
        .closed = true;
    let closed = update(&hosted);
    assert_eq!(closed.state, ChangePullRequestState::ClosedUnmerged);
    assert!(!closed.is_live());

    hosted
        .pull_requests
        .borrow_mut()
        .get_mut(&2)
        .unwrap()
        .closed = false;
    let merge = hosted.merge(2, "merge");
    let merged = update(&hosted);
    assert_eq!(merged.state, ChangePullRequestState::Merged);
    assert_eq!(merged.merge_commit_oid.as_ref(), Some(&merge));
    assert!(merged.is_live() && merged.whole_change);

    // An open revert has taken nothing back yet.
    hosted.open(
        9,
        "master",
        "revert-2-to-master",
        "Revert \"Bring it over\"",
        |git| {
            git.git(&["revert", "--no-edit", "-m", "1", &merge]);
        },
    );
    assert_eq!(update(&hosted).reverted_by_number, None);
    hosted.merge(9, "merge");
    let reverted = update(&hosted);
    assert_eq!(reverted.reverted_by_number, Some(9));
    assert!(!reverted.is_live());
}

#[test]
fn one_refresh_asks_a_bounded_number_of_questions_and_the_next_goes_on() {
    let hosted = Hosted::new();
    let numbers = (1..=60).collect::<Vec<u64>>();
    let start = hosted.oid("development");
    // One Git call makes all the branches.
    let branches = numbers
        .iter()
        .map(|number| format!("{start}:refs/heads/change-{number}"))
        .collect::<Vec<_>>();
    let mut fetch = vec!["fetch", "--quiet", "."];
    fetch.extend(branches.iter().map(String::as_str));
    hosted.git(&fetch);
    for number in &numbers {
        let branch = format!("change-{number}");
        hosted.pull_requests.borrow_mut().insert(
            *number,
            PullRequest {
                title: branch.clone(),
                base: "development".into(),
                start: start.clone(),
                branch,
                merged_head: None,
                merged: None,
                closed: false,
            },
        );
    }
    hosted.open(99, "master", "hotfix", "Hotfix", |git| {
        git.commit("pay.txt", &[(20, "hotfix")], "Hotfix");
    });
    let mut plan = ChangeMatchPlan {
        settled_numbers: numbers.iter().copied().collect(),
        ..Default::default()
    };
    plan.firsts = numbers
        .iter()
        .map(|number| hosted.first(Some(&format!("task-{number}")), *number))
        .collect();
    let first = hosted.observe(&plan);
    assert_eq!(hosted.facts_requests.get(), MAX_FACTS_REQUESTS_PER_REFRESH);
    assert_eq!(first.undecided, HashSet::from([99]));
    assert_eq!(first.failure, None);
    // The next goes on where this one stopped, and can tell.
    assert_eq!(
        hosted.observe(&plan),
        ChangePullRequestObservation::default()
    );
}

#[test]
fn a_release_pull_request_lists_the_changes_its_head_contains() {
    let hosted = Hosted::new();
    two_changes_of_one_ticket(&hosted);
    let one = hosted.merge(1, "squash");
    let release_head = hosted.oid("development");
    let two = hosted.merge(2, "squash");
    let landing = |task: &str, branch: &str, commit: &str| termloop_domain::TaskLanding {
        task_id: task.into(),
        branch: branch.into(),
        commit_oid: commit.into(),
        pull_request_number: Some(1),
        landed_at_epoch_ms: 1,
        before_followed: false,
    };
    let followed = |task: &str, landings| FollowedTaskChange {
        task_id: task.into(),
        number: 1,
        repository: "acme/widgets".into(),
        closed_unmerged: false,
        head_oid: None,
        landings,
        not_carried: vec![],
        needs_developer: false,
    };
    let tasks = [
        followed("one", vec![landing("one", "development", &one)]),
        // Merged after the head the release pull request stands at.
        followed("two", vec![landing("two", "development", &two)]),
        followed(
            "there",
            vec![
                landing("there", "development", &one),
                landing("there", "master", &one),
            ],
        ),
        followed("open", vec![]),
    ];
    let listed = || {
        vec![ListedRelease {
            number: 50,
            title: "Release".into(),
            url: "https://github.com/acme/widgets/pull/50".into(),
            from_branch: "development".into(),
            to_branch: "master".into(),
            head_oid: release_head.clone(),
            draft: false,
        }]
    };
    let cache = Default::default();
    hosted.failure.set(Some(ProviderFailure::Offline));
    let failed = observe_releases(&hosted, &repository(), &cache, listed(), &tasks);
    assert!(!failed.releases[0].complete && failed.releases[0].task_ids.is_empty());
    assert!(failed.failure.is_some());
    hosted.failure.set(None);
    hosted.compares.set(0);
    for _ in 0..2 {
        let seen = observe_releases(&hosted, &repository(), &cache, listed(), &tasks);
        assert!(seen.releases[0].complete);
        assert_eq!(seen.releases[0].task_ids, ["one"]);
    }
    // Asked once for this head.
    assert_eq!(hosted.compares.get(), 2);
}
