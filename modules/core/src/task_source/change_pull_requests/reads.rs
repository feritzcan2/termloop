//! The bounded, remembered reads of one refresh. A diff or a merged pull
//! request never changes for one commit, so what was read once is not read
//! again; it is only a cache, and losing it costs reading again.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use termloop_providers::{
    ChangeDiffOf, ChangePullRequestFacts, CommitComparison, GitHubClient, GitHubRepository,
    MAX_CHANGE_FACTS_PULL_REQUESTS, ProviderFailure,
};

use crate::task_source::TaskSourceFailure;
use crate::task_source::pull_request::provider_failure;
use crate::task_source::pull_request_landing::PullRequestLandingHost;

const PROVIDER_DEADLINE: Duration = Duration::from_secs(8);
/// All of one refresh's reads together.
const REFRESH_DEADLINE: Duration = Duration::from_secs(40);
pub(super) const MAX_FACTS_REQUESTS_PER_REFRESH: usize = 10;
pub(super) const MAX_DIFFS_PER_REFRESH: usize = 20;
const MAX_REMEMBERED: usize = 2_000;

/// The host questions recognising a change asks. `GitHubClient` answers
/// them; tests use a fake.
pub(crate) trait ChangePullRequestHost: PullRequestLandingHost {
    fn facts(
        &self,
        repository: &GitHubRepository,
        numbers: &[u64],
    ) -> Result<Vec<Option<ChangePullRequestFacts>>, ProviderFailure>;

    fn diff(
        &self,
        repository: &GitHubRepository,
        of: &ChangeDiffOf,
    ) -> Result<Option<Vec<u8>>, ProviderFailure>;
}

impl ChangePullRequestHost for GitHubClient {
    fn facts(
        &self,
        repository: &GitHubRepository,
        numbers: &[u64],
    ) -> Result<Vec<Option<ChangePullRequestFacts>>, ProviderFailure> {
        self.change_pull_request_facts(repository, numbers, PROVIDER_DEADLINE)
    }

    fn diff(
        &self,
        repository: &GitHubRepository,
        of: &ChangeDiffOf,
    ) -> Result<Option<Vec<u8>>, ProviderFailure> {
        self.change_diff(repository, of, PROVIDER_DEADLINE)
    }
}

/// Git's stable patch id of a diff; `None` when the diff cannot have one.
pub(crate) type PatchId<'a> = &'a dyn Fn(Vec<u8>) -> Result<Option<String>, ProviderFailure>;

/// This refresh could not read what it needed. Nothing is concluded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct NotRead;

#[derive(Debug, Default)]
struct Remembered {
    facts: HashMap<(String, u64), Option<ChangePullRequestFacts>>,
    patches: HashMap<(String, ChangeDiffOf, String), Option<String>>,
    contained: HashMap<(String, String, String), bool>,
}

/// Shared by every refresh of this server; never stored.
#[derive(Debug, Clone, Default)]
pub(crate) struct ChangeReadCache(Arc<Mutex<Remembered>>);

impl ChangeReadCache {
    fn get(&self) -> MutexGuard<'_, Remembered> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

pub(super) struct Reads<'a> {
    pub(super) host: &'a dyn ChangePullRequestHost,
    pub(super) repository: &'a GitHubRepository,
    patch_id: PatchId<'a>,
    cache: &'a ChangeReadCache,
    name: String,
    facts_left: usize,
    diffs_left: usize,
    compares_left: usize,
    deadline: Option<termloop_platform::MonotonicDeadline>,
    pub(super) failure: Cell<Option<TaskSourceFailure>>,
    /// Asking on would fail the same way.
    unreachable: Cell<bool>,
}

impl<'a> Reads<'a> {
    pub(super) fn new(
        host: &'a dyn ChangePullRequestHost,
        repository: &'a GitHubRepository,
        patch_id: PatchId<'a>,
        cache: &'a ChangeReadCache,
    ) -> Self {
        Self {
            host,
            repository,
            patch_id,
            cache,
            name: format!("{}/{}", repository.owner, repository.name).to_ascii_lowercase(),
            facts_left: MAX_FACTS_REQUESTS_PER_REFRESH,
            diffs_left: MAX_DIFFS_PER_REFRESH,
            compares_left:
                crate::task_source::pull_request_landing::MAX_CONTAINMENT_CHECKS_PER_REFRESH,
            deadline: termloop_platform::MonotonicDeadline::after(REFRESH_DEADLINE).ok(),
            failure: Cell::new(None),
            unreachable: Cell::new(false),
        }
    }

    /// For a count of a whole repository's history, which is not a refresh
    /// and has time of its own.
    pub(super) fn with_budget(mut self, reads: usize, deadline: Duration) -> Self {
        self.facts_left = reads;
        self.diffs_left = reads * 20;
        self.compares_left = reads * 50;
        self.deadline = termloop_platform::MonotonicDeadline::after(deadline).ok();
        self
    }

    fn may_read(&self) -> bool {
        !self.unreachable.get()
            && self
                .deadline
                .as_ref()
                .is_some_and(|deadline| deadline.remaining().is_some_and(|left| !left.is_zero()))
    }

    pub(super) fn failed(&self, failure: ProviderFailure) -> NotRead {
        if self.failure.get().is_none() {
            self.failure.set(Some(provider_failure(failure)));
        }
        // One pull request GitHub cannot answer for must not hold the others.
        if failure != ProviderFailure::ProviderFailure {
            self.unreachable.set(true);
        }
        NotRead
    }

    /// Reads the facts of every `(number, head, merged)` that is not
    /// remembered as it is now, within this refresh's requests.
    pub(super) fn load_facts(&mut self, wanted: &[(u64, &str, bool)]) {
        let mut missing = wanted
            .iter()
            .filter(|(number, head, merged)| self.facts(*number, head, *merged).is_err())
            .map(|(number, ..)| *number)
            .collect::<Vec<_>>();
        missing.sort_unstable();
        missing.dedup();
        for batch in missing.chunks(MAX_CHANGE_FACTS_PULL_REQUESTS) {
            match self.ask_facts(batch) {
                // One very large pull request must not hide the others.
                Err(ProviderFailure::OutputLimit) if batch.len() > 1 => {
                    for number in batch {
                        match self.ask_facts(std::slice::from_ref(number)) {
                            Ok(()) => {}
                            Err(ProviderFailure::OutputLimit) => self.remember_facts(*number, None),
                            Err(failure) => {
                                self.failed(failure);
                            }
                        }
                    }
                }
                Err(ProviderFailure::OutputLimit) => self.remember_facts(batch[0], None),
                Err(failure) => {
                    self.failed(failure);
                }
                Ok(()) => {}
            }
        }
    }

    fn ask_facts(&mut self, numbers: &[u64]) -> Result<(), ProviderFailure> {
        if self.facts_left == 0 || !self.may_read() {
            return Ok(());
        }
        self.facts_left -= 1;
        let answers = self.host.facts(self.repository, numbers)?;
        for (number, facts) in numbers.iter().zip(answers) {
            self.remember_facts(*number, facts);
        }
        Ok(())
    }

    fn remember_facts(&self, number: u64, facts: Option<ChangePullRequestFacts>) {
        let mut cache = self.cache.get();
        if cache.facts.len() >= MAX_REMEMBERED {
            cache.facts.clear();
        }
        cache.facts.insert((self.name.clone(), number), facts);
    }

    /// The facts for exactly this head, and its merge when it has merged.
    /// `Ok(None)` when the host has no usable description of it.
    pub(super) fn facts(
        &self,
        number: u64,
        head: &str,
        merged: bool,
    ) -> Result<Option<ChangePullRequestFacts>, NotRead> {
        let cache = self.cache.get();
        match cache.facts.get(&(self.name.clone(), number)) {
            Some(Some(facts))
                if facts.head_oid == head && (!merged || !facts.merged.is_empty()) =>
            {
                Ok(Some(facts.clone()))
            }
            Some(None) => Ok(None),
            _ => Err(NotRead),
        }
    }

    /// The facts last read, for whichever head the host then had.
    pub(super) fn latest_facts(
        &self,
        number: u64,
    ) -> Result<Option<ChangePullRequestFacts>, NotRead> {
        self.cache
            .get()
            .facts
            .get(&(self.name.clone(), number))
            .cloned()
            .ok_or(NotRead)
    }

    /// Whether the pull request still has the head its facts were read for.
    pub(super) fn still_at_head(
        &mut self,
        facts: &ChangePullRequestFacts,
    ) -> Result<bool, NotRead> {
        if !facts.merged.is_empty() {
            return Ok(true);
        }
        if self.facts_left == 0 || !self.may_read() {
            return Err(NotRead);
        }
        self.facts_left -= 1;
        let now = self
            .host
            .facts(self.repository, &[facts.number])
            .map_err(|failure| self.failed(failure))?
            .pop()
            .flatten();
        if now
            .as_ref()
            .is_some_and(|now| now.head_oid == facts.head_oid)
        {
            return Ok(true);
        }
        // The diff read for the older head may be the newer one's.
        self.cache.get().patches.retain(|(name, of, _), _| {
            *name != self.name || *of != ChangeDiffOf::PullRequest(facts.number)
        });
        self.remember_facts(facts.number, now);
        Err(NotRead)
    }

    pub(super) fn patch_id(
        &mut self,
        of: &ChangeDiffOf,
        head: &str,
    ) -> Result<Option<String>, NotRead> {
        let key = (self.name.clone(), of.clone(), head.to_owned());
        if let Some(known) = self.cache.get().patches.get(&key) {
            return Ok(known.clone());
        }
        if self.diffs_left == 0 || !self.may_read() {
            return Err(NotRead);
        }
        self.diffs_left -= 1;
        let diff = self
            .host
            .diff(self.repository, of)
            .map_err(|failure| self.failed(failure))?;
        let id = match diff {
            Some(diff) => (self.patch_id)(diff).map_err(|failure| self.failed(failure))?,
            None => None,
        };
        let mut cache = self.cache.get();
        if cache.patches.len() >= MAX_REMEMBERED {
            cache.patches.clear();
        }
        cache.patches.insert(key, id.clone());
        Ok(id)
    }

    /// Whether `commit` is contained in `head`.
    pub(super) fn contains(&mut self, commit: &str, head: &str) -> Result<bool, NotRead> {
        let key = (self.name.clone(), commit.to_owned(), head.to_owned());
        if let Some(known) = self.cache.get().contained.get(&key) {
            return Ok(*known);
        }
        if self.compares_left == 0 || !self.may_read() {
            return Err(NotRead);
        }
        self.compares_left -= 1;
        let contained = self
            .host
            .compare(self.repository, commit, head)
            .map(CommitComparison::contains_base)
            .map_err(|failure| self.failed(failure))?;
        let mut cache = self.cache.get();
        if cache.contained.len() >= MAX_REMEMBERED {
            cache.contained.clear();
        }
        cache.contained.insert(key, contained);
        Ok(contained)
    }
}
