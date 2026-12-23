//! Which later pull requests are which change. Asks the host, so it never
//! runs under the core lock; what it finds is applied by the parent module.
//!
//! Whose change it is, strongest first: a cherry-pick trailer that names one
//! of the change's commits, the same stable patch ids, and only then the same
//! ticket. That it is the whole change only the patch ids prove. Every pull
//! request is tried on the first two before any is tried on the third, so a
//! ticket never takes a change another one proves.

use std::collections::{HashMap, HashSet};

use termloop_domain::{
    ChangePullRequestMatch, ChangePullRequestState, TaskChangePullRequest,
    UNMATCHED_CHANGE_TASKS_MAX,
};
use termloop_providers::{
    ChangePullRequestFacts, FollowedPullRequestState, GitHubRepository, MAX_FOLLOWED_PULL_REQUESTS,
};

use super::evidence::{
    Code, CommitsCompared, Trailers, clean_picks, is_revert, same_code, ticket_keys, trailers,
};
use super::reads::{ChangePullRequestHost, ChangeReadCache, NotRead, PatchId, Reads};
use crate::task_source::TaskSourceFailure;

/// Most changes one refresh compares a later pull request with, the newest
/// first.
const MAX_FIRST_CHANGES: usize = 200;

/// A change's own pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FirstChange {
    /// `None` for an open pull request that has no Task yet.
    pub(crate) task_id: Option<String>,
    pub(crate) number: u64,
    pub(crate) head_oid: Option<String>,
    pub(crate) merged: bool,
}

/// An open pull request this refresh listed and trusts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListedPullRequest {
    pub(crate) number: u64,
    pub(crate) base_branch: String,
    pub(crate) head_oid: String,
}

/// What a refresh needs to know, planned under the core lock.
#[derive(Debug, Clone, Default)]
pub(crate) struct ChangeMatchPlan {
    pub(crate) firsts: Vec<FirstChange>,
    /// The later pull requests those changes already have.
    pub(crate) known: Vec<TaskChangePullRequest>,
    /// Pull requests that are a Task of their own, archived or not, that an
    /// archived Task has, or that a person ignores.
    pub(crate) settled_numbers: HashSet<u64>,
    pub(crate) cache: ChangeReadCache,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangePullRequestObservation {
    /// New and changed records. Their comparison is the one that was known.
    pub pull_requests: Vec<TaskChangePullRequest>,
    /// `(number, head, possible Tasks)` of those joined to none.
    pub unmatched: Vec<(u64, String, Vec<String>)>,
    /// Pull requests this refresh could not decide about. They are not
    /// imported as changes of their own until one can.
    pub undecided: HashSet<u64>,
    pub failure: Option<TaskSourceFailure>,
}

pub(crate) struct Matching<'a> {
    pub(crate) host: &'a dyn ChangePullRequestHost,
    pub(crate) repository: &'a GitHubRepository,
    pub(crate) tracked_branches: &'a [String],
    pub(crate) patch_id: PatchId<'a>,
    pub(crate) rotation: usize,
}

impl Matching<'_> {
    pub(crate) fn observe(
        &self,
        plan: &ChangeMatchPlan,
        listed: &[ListedPullRequest],
    ) -> ChangePullRequestObservation {
        let mut observation = ChangePullRequestObservation::default();
        let mut reads = Reads::new(self.host, self.repository, self.patch_id, &plan.cache);
        let mut records = plan.known.clone();
        self.follow(&mut records, listed, &reads);

        let mut open = listed
            .iter()
            .filter(|pull_request| {
                self.order(&pull_request.base_branch) > Some(0)
                    && !plan.settled_numbers.contains(&pull_request.number)
                    && !records
                        .iter()
                        .any(|record| record.number == pull_request.number)
            })
            .collect::<Vec<_>>();
        open.sort_by_key(|pull_request| pull_request.number);

        let joined = records
            .iter()
            .map(|record| record.number)
            .collect::<HashSet<_>>();
        let mut firsts = plan.firsts.clone();
        firsts.extend(
            listed
                .iter()
                .filter(|pull_request| {
                    !plan.settled_numbers.contains(&pull_request.number)
                        && !joined.contains(&pull_request.number)
                })
                .map(|pull_request| FirstChange {
                    task_id: None,
                    number: pull_request.number,
                    head_oid: Some(pull_request.head_oid.clone()),
                    merged: false,
                }),
        );
        firsts.sort_by_key(|first| std::cmp::Reverse(first.number));
        firsts.truncate(MAX_FIRST_CHANGES);

        self.refresh_evidence(&mut records, &firsts, &mut reads);
        if !open.is_empty() {
            self.match_new(&open, &firsts, &mut records, &mut reads, &mut observation);
        }
        observation.pull_requests = records
            .into_iter()
            .filter(|record| !plan.known.contains(record))
            .collect();
        observation.failure = reads.failure.get();
        observation
    }

    fn order(&self, branch: &str) -> Option<usize> {
        self.tracked_branches.iter().position(|name| name == branch)
    }

    /// Where the known later pull requests are now: open with this head,
    /// merged, closed, or taken back by a merged revert.
    fn follow(
        &self,
        records: &mut [TaskChangePullRequest],
        listed: &[ListedPullRequest],
        reads: &Reads<'_>,
    ) {
        for record in records.iter_mut() {
            if let Some(open) = listed.iter().find(|open| open.number == record.number) {
                record.state = ChangePullRequestState::Open;
                record.head_oid = open.head_oid.clone();
                record.target_branch = open.base_branch.clone();
            }
        }
        let is_open = |number: u64| listed.iter().any(|open| open.number == number);
        let mut numbers = records
            .iter()
            .filter(|record| record.is_live() && !is_open(record.number))
            .map(|record| record.number)
            .collect::<Vec<_>>();
        if numbers.is_empty() {
            return;
        }
        numbers.sort_unstable();
        numbers.dedup();
        if numbers.len() > MAX_FOLLOWED_PULL_REQUESTS {
            let start = self.rotation % numbers.len();
            numbers.rotate_left(start);
            numbers.truncate(MAX_FOLLOWED_PULL_REQUESTS);
        }
        let merges = match self
            .host
            .merges(self.repository, self.tracked_branches, &numbers)
        {
            Ok(merges) => merges,
            Err(failure) => {
                reads.failed(failure);
                return;
            }
        };
        for (number, state) in &merges.followed {
            for record in records.iter_mut().filter(|record| record.number == *number) {
                match state {
                    FollowedPullRequestState::Merged(merged) => {
                        record.state = ChangePullRequestState::Merged;
                        record.head_oid = merged.head_oid.clone();
                        record.target_branch = merged.base_branch.clone();
                        record.merge_commit_oid = Some(merged.merge_commit_oid.clone());
                        record.merged_at_epoch_ms = Some(merged.merged_at_epoch_ms);
                    }
                    FollowedPullRequestState::ClosedUnmerged => {
                        record.state = ChangePullRequestState::ClosedUnmerged;
                    }
                    FollowedPullRequestState::Open | FollowedPullRequestState::Unknown => {}
                }
            }
        }
        // GitHub's own revert of pull request 12 comes from `revert-12-…`.
        let repository = format!("{}/{}", self.repository.owner, self.repository.name);
        for record in records.iter_mut().filter(|record| record.is_live()) {
            let Some(merged_at) = record.merged_at_epoch_ms else {
                continue;
            };
            let prefix = format!("revert-{}-", record.number);
            record.reverted_by_number = merges
                .merged
                .iter()
                .find(|merged| {
                    merged.head_branch.starts_with(&prefix)
                        && merged.base_branch == record.target_branch
                        && merged.merged_at_epoch_ms >= merged_at
                        && !merged.cross_repository
                        && merged.head_repository.eq_ignore_ascii_case(&repository)
                })
                .map(|merged| merged.number);
        }
    }

    /// Computes the evidence again for known pairs where a head moved, or
    /// where the change has merged since and a trailer may name its merge.
    fn refresh_evidence(
        &self,
        records: &mut [TaskChangePullRequest],
        firsts: &[FirstChange],
        reads: &mut Reads<'_>,
    ) {
        let first_of = |record: &TaskChangePullRequest| {
            firsts
                .iter()
                .find(|first| first.task_id.as_deref() == Some(record.task_id.as_str()))
                .and_then(|first| Some((first, first.head_oid.as_deref()?)))
        };
        let due = |record: &TaskChangePullRequest| {
            record.is_live()
                && first_of(record).is_some_and(|(first, head)| {
                    record.matched_first_head_oid != head
                        || record.matched_head_oid != record.head_oid
                        || (first.merged && !record.merge_known && !record.whole_change)
                })
        };
        let mut wanted = Vec::new();
        for record in records.iter().filter(|record| due(record)) {
            if let Some((first, head)) = first_of(record) {
                wanted.push((first.number, head, first.merged));
                wanted.push((record.number, record.head_oid.as_str(), false));
            }
        }
        reads.load_facts(&wanted);
        for record in records.iter_mut().filter(|record| due(record)) {
            let Some((first, head)) = first_of(record) else {
                continue;
            };
            let (Ok(one), Ok(other)) = (
                reads.facts(first.number, head, first.merged),
                reads.facts(record.number, &record.head_oid, false),
            ) else {
                continue;
            };
            let evidence = match (one, other) {
                (Some(one), Some(other)) => match proven(&one, &other, reads) {
                    Ok(evidence) => evidence,
                    Err(NotRead) => continue,
                },
                _ => None,
            };
            // What once joined it stays joined; it just proves nothing now.
            let (matched_by, whole_change) = evidence.unwrap_or((record.matched_by, false));
            record.matched_by = matched_by;
            record.whole_change = whole_change;
            record.matched_first_head_oid = head.to_owned();
            record.matched_head_oid = record.head_oid.clone();
            record.merge_known = first.merged;
        }
    }

    fn match_new(
        &self,
        open: &[&ListedPullRequest],
        firsts: &[FirstChange],
        records: &mut Vec<TaskChangePullRequest>,
        reads: &mut Reads<'_>,
        observation: &mut ChangePullRequestObservation,
    ) {
        let mut wanted = open
            .iter()
            .map(|second| (second.number, second.head_oid.as_str(), false))
            .collect::<Vec<_>>();
        reads.load_facts(&wanted);
        wanted = firsts
            .iter()
            .map(|first| {
                let head = first.head_oid.as_deref().unwrap_or_default();
                (first.number, head, first.merged)
            })
            .collect();
        reads.load_facts(&wanted);
        let mut first_facts = HashMap::new();
        for first in firsts {
            match reads.latest_facts(first.number) {
                Ok(facts) => {
                    first_facts.extend(facts.map(|facts| (first.number, facts)));
                }
                // The change that could not be read may be the one: nothing
                // is decided without it.
                Err(NotRead) => {
                    observation
                        .undecided
                        .extend(open.iter().map(|second| second.number));
                    return;
                }
            }
        }
        let mut by_ticket = Vec::new();
        for second in open {
            let facts = match reads.facts(second.number, &second.head_oid, false) {
                Ok(Some(facts)) => facts,
                Ok(None) => continue,
                Err(NotRead) => {
                    observation.undecided.insert(second.number);
                    continue;
                }
            };
            let possible = firsts
                .iter()
                .filter(|first| first.number != second.number)
                .filter_map(|first| Some((first, first_facts.get(&first.number)?)))
                .filter(|(_, first)| {
                    self.order(&first.base_branch) < self.order(&second.base_branch)
                        && self.order(&first.base_branch).is_some()
                })
                .collect::<Vec<_>>();
            match by_code(&possible, &facts, reads) {
                Err(NotRead) => {
                    observation.undecided.insert(second.number);
                }
                Ok(ByCode::Joined(matches)) => {
                    join(second, &matches, records, observation);
                }
                Ok(ByCode::Several(firsts)) => several(second, &firsts, observation),
                Ok(ByCode::None) => by_ticket.push((*second, facts, possible)),
            }
        }
        for (second, facts, possible) in by_ticket {
            let keys = ticket_keys(&facts);
            if keys.is_empty() || is_revert(&facts) {
                continue;
            }
            let same_ticket = possible
                .into_iter()
                .filter(|(_, first)| !keys.is_disjoint(&ticket_keys(first)))
                // One that is proven to be the change leaves none to guess.
                .filter(|(first, _)| {
                    !records.iter().any(|record| {
                        Some(record.task_id.as_str()) == first.task_id.as_deref()
                            && record.target_branch == second.base_branch
                            && record.is_live()
                            && record.matched_by != ChangePullRequestMatch::Ticket
                    })
                })
                .collect::<Vec<_>>();
            match same_ticket.as_slice() {
                [] => {}
                // Now that there is one, its commits are compared whatever
                // they are called: the same code needs no agent.
                [first] => match proven(first.1, &facts, reads) {
                    Ok(evidence) => join(
                        second,
                        &[(
                            *first,
                            evidence.unwrap_or((ChangePullRequestMatch::Ticket, false)),
                        )],
                        records,
                        observation,
                    ),
                    Err(NotRead) => {
                        observation.undecided.insert(second.number);
                    }
                },
                several_firsts => several(second, several_firsts, observation),
            }
        }
    }
}

/// A change and the facts of its own pull request.
pub(super) type First<'a> = (&'a FirstChange, &'a ChangePullRequestFacts);
/// How it matches, and whether that proves the whole change.
pub(super) type Evidence = (ChangePullRequestMatch, bool);

pub(super) enum ByCode<'a> {
    Joined(Vec<(First<'a>, Evidence)>),
    Several(Vec<First<'a>>),
    None,
}

pub(super) fn proven(
    first: &ChangePullRequestFacts,
    second: &ChangePullRequestFacts,
    reads: &mut Reads<'_>,
) -> Result<Option<Evidence>, NotRead> {
    let named = trailers(first, second);
    let mut code = same_code(first, second, CommitsCompared::All, reads)?;
    if code != Code::Same && named == Trailers::Whole {
        code = clean_picks(second, reads)?;
    }
    Ok(match (named, code) {
        (Trailers::None, Code::Same) => Some((ChangePullRequestMatch::SameCode, true)),
        (Trailers::None, Code::Differs | Code::Unknown) => None,
        (_, Code::Same) => Some((ChangePullRequestMatch::Trailer, true)),
        (_, Code::Differs | Code::Unknown) => Some((ChangePullRequestMatch::Trailer, false)),
    })
}

pub(super) fn by_code<'a>(
    possible: &[First<'a>],
    second: &ChangePullRequestFacts,
    reads: &mut Reads<'_>,
) -> Result<ByCode<'a>, NotRead> {
    // One pull request may carry the commits of several tickets: each change
    // it names has it.
    let mut named = Vec::new();
    for (first, facts) in possible {
        if trailers(facts, second) != Trailers::None
            && let Some(evidence) = proven(facts, second, reads)?
        {
            named.push(((*first, *facts), evidence));
        }
    }
    if !named.is_empty() {
        return Ok(ByCode::Joined(named));
    }
    let mut same = Vec::new();
    for (first, facts) in possible {
        if same_code(facts, second, CommitsCompared::Alike, reads)? == Code::Same {
            same.push((*first, *facts));
        }
    }
    if same.len() > 1 {
        let keys = ticket_keys(second);
        let named = same
            .iter()
            .filter(|(_, facts)| !keys.is_disjoint(&ticket_keys(facts)))
            .copied()
            .collect::<Vec<_>>();
        if named.len() == 1 {
            same = named;
        }
    }
    Ok(match same.as_slice() {
        [] => ByCode::None,
        [first] => ByCode::Joined(vec![(*first, (ChangePullRequestMatch::SameCode, true))]),
        several => ByCode::Several(several.to_vec()),
    })
}

fn join(
    second: &ListedPullRequest,
    firsts: &[(First<'_>, Evidence)],
    records: &mut Vec<TaskChangePullRequest>,
    observation: &mut ChangePullRequestObservation,
) {
    let mut has_task = false;
    for ((first, facts), (matched_by, whole_change)) in firsts {
        let Some(task_id) = &first.task_id else {
            continue;
        };
        has_task = true;
        records.push(TaskChangePullRequest {
            task_id: task_id.clone(),
            number: second.number,
            target_branch: second.base_branch.clone(),
            state: ChangePullRequestState::Open,
            head_oid: second.head_oid.clone(),
            matched_by: *matched_by,
            matched_first_head_oid: facts.head_oid.clone(),
            matched_head_oid: second.head_oid.clone(),
            whole_change: *whole_change,
            merge_known: !facts.merged.is_empty(),
            merge_commit_oid: None,
            merged_at_epoch_ms: None,
            reverted_by_number: None,
            comparison: None,
        });
    }
    // Its change is a pull request that becomes a Task first.
    if !has_task {
        observation.undecided.insert(second.number);
    }
}

fn several(
    second: &ListedPullRequest,
    firsts: &[First<'_>],
    observation: &mut ChangePullRequestObservation,
) {
    let task_ids = firsts
        .iter()
        .filter_map(|(first, _)| first.task_id.clone())
        .take(UNMATCHED_CHANGE_TASKS_MAX)
        .collect::<Vec<_>>();
    if !task_ids.is_empty() {
        observation
            .unmatched
            .push((second.number, second.head_oid.clone(), task_ids));
    }
}
