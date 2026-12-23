//! From one branch to the next: which of the changes that came onto the later
//! one was on the earlier one before, and how it is recognised.
//!
//! A change is a pull request merged into the earlier branch. It came with
//! the first step of the later branch's history that contains its merge
//! result, or in a squashed release whose head contained it, or in a pull
//! request of its own that is recognised as it. A pull request of its own
//! counts once, and so does a push that no pull request explains.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use termloop_domain::{
    CHANGE_HISTORY_EXAMPLES_PER_CLASS, ChangeHistoryClass as Class, ChangeHistoryExample,
    ChangeHistoryHop, ChangePullRequestMatch,
};
use termloop_gitio::BranchLanding;
use termloop_providers::{
    ChangeDiffOf, ChangePullRequestFacts, GitHubRepository, MergedPullRequest,
    change_commit_message,
};

use super::super::evidence::{is_revert, landed_commits, same_commits, ticket_keys, tickets_in};
use super::super::matching::{ByCode, FirstChange, by_code, proven};
use super::super::reads::{NotRead, Reads};
use super::{BranchRead, DAY_MS};
use crate::task_source::pull_request_landing::carrier;

/// An earlier change this old is expected on the later branch.
const EXPECTED_AFTER_MS: u64 = 7 * DAY_MS;

pub(super) struct Hop<'a> {
    pub(super) from: &'a BranchRead,
    pub(super) to: &'a BranchRead,
    pub(super) branches: &'a [String],
    pub(super) repository: &'a GitHubRepository,
    pub(super) since: u64,
    pub(super) now: u64,
    pub(super) landed: &'a RefCell<HashMap<u64, (String, usize)>>,
}

/// A pull request merged into the earlier branch.
struct Earlier<'a> {
    merged: &'a MergedPullRequest,
    facts: Option<ChangePullRequestFacts>,
    arrival: Option<Arrival>,
    /// It is on the later branch, though not known since when.
    there: bool,
}

#[derive(Clone, Copy)]
struct Arrival {
    at: u64,
    /// What it counts as; `None` when what brought it counts for itself.
    class: Option<Class>,
    later_number: Option<u64>,
}

struct Unit {
    class: Class,
    at: u64,
    earlier_number: Option<u64>,
    later_number: Option<u64>,
}

impl Hop<'_> {
    /// The counts, and whether something could not be described by GitHub.
    pub(super) fn count(&self, reads: &mut Reads<'_>) -> Result<(ChangeHistoryHop, bool), NotRead> {
        let repository = format!("{}/{}", self.repository.owner, self.repository.name);
        let carries = |merged: &MergedPullRequest| carrier(merged, &repository, self.branches);
        let mut earlier = self
            .from
            .merged
            .iter()
            .filter(|merged| !carries(merged))
            .map(|merged| Earlier {
                merged,
                facts: None,
                arrival: None,
                there: false,
            })
            .collect::<Vec<_>>();
        let carriers = self
            .to
            .merged
            .iter()
            .filter(|merged| carries(merged))
            .collect::<Vec<_>>();
        let carrier_numbers = carriers
            .iter()
            .map(|merged| merged.number)
            .collect::<HashSet<_>>();

        let explained = self.by_containment(&mut earlier, &carriers, &carrier_numbers, reads)?;
        let mut brought = HashMap::<u64, usize>::new();
        for arrival in earlier.iter().filter_map(|change| change.arrival) {
            if let Some(number) = arrival.later_number {
                *brought.entry(number).or_default() += 1;
            }
        }
        let own = self
            .to
            .merged
            .iter()
            .filter(|merged| {
                merged.merged_at_epoch_ms >= self.since
                    && !carries(merged)
                    && !brought.contains_key(&merged.number)
            })
            .collect::<Vec<_>>();
        let mut incomplete = self.load(&mut earlier, &own, &carriers, reads)?;
        let mut units = Vec::new();
        incomplete |= self.by_evidence(&mut earlier, &own, &mut units, reads)?;
        self.direct_pushes(&mut earlier, &explained, &mut units, reads)?;

        let second_pull_requests = units
            .iter()
            .filter(|unit| unit.later_number.is_some() && unit.class != Class::NotFound)
            .count()
            + brought
                .iter()
                .filter(|(number, changes)| {
                    **changes == 1
                        && earlier.iter().any(|change| {
                            change.arrival.is_some_and(|arrival| {
                                arrival.class == Some(Class::SameCommits)
                                    && arrival.later_number == Some(**number)
                                    && arrival.at >= self.since
                            })
                        })
                })
                .count();
        units.extend(earlier.iter().filter_map(|change| {
            let arrival = change.arrival?;
            Some(Unit {
                class: arrival.class?,
                at: arrival.at,
                earlier_number: Some(change.merged.number),
                later_number: arrival.later_number,
            })
        }));
        units.retain(|unit| unit.at >= self.since);
        units.sort_by_key(|unit| std::cmp::Reverse((unit.at, unit.later_number)));

        let mut hop = ChangeHistoryHop {
            from_branch: self.from.name.clone(),
            to_branch: self.to.name.clone(),
            changes: units.len() as u64,
            released: 0,
            same_commits: 0,
            same_code: 0,
            picked: 0,
            same_ticket: 0,
            direct_pushes: 0,
            not_found: 0,
            release_pull_requests: carriers
                .iter()
                .filter(|merged| merged.merged_at_epoch_ms >= self.since)
                .count() as u64,
            second_pull_requests: second_pull_requests as u64,
            median_delay_ms: None,
            p90_delay_ms: None,
            not_on_later: 0,
            not_on_later_examples: vec![],
            examples: vec![],
        };
        for unit in &units {
            *hop.count_mut(unit.class) += 1;
            if (unit.earlier_number.is_some() || unit.later_number.is_some())
                && hop
                    .examples
                    .iter()
                    .filter(|example| example.class == unit.class)
                    .count()
                    < CHANGE_HISTORY_EXAMPLES_PER_CLASS
            {
                hop.examples.push(ChangeHistoryExample {
                    class: unit.class,
                    earlier_number: unit.earlier_number,
                    later_number: unit.later_number,
                });
            }
        }
        let mut delays = earlier
            .iter()
            .filter_map(|change| {
                let at = change
                    .arrival
                    .filter(|arrival| arrival.at >= self.since)?
                    .at;
                Some(at.saturating_sub(change.merged.merged_at_epoch_ms))
            })
            .collect::<Vec<_>>();
        delays.sort_unstable();
        hop.median_delay_ms = percentile(&delays, 50);
        hop.p90_delay_ms = percentile(&delays, 90);
        let missing = earlier
            .iter()
            .rev()
            .filter(|change| {
                let at = change.merged.merged_at_epoch_ms;
                !change.there
                    && at >= self.since
                    && at <= self.now.saturating_sub(EXPECTED_AFTER_MS)
            })
            .map(|change| change.merged.number)
            .collect::<Vec<_>>();
        hop.not_on_later = missing.len() as u64;
        hop.not_on_later_examples = missing
            .into_iter()
            .take(CHANGE_HISTORY_EXAMPLES_PER_CLASS)
            .collect();
        Ok((hop, incomplete))
    }

    /// Releases that were squashed or rebased, so nothing they brought kept
    /// its commit.
    fn rewritten<'b>(
        &self,
        carriers: &'b [&'b MergedPullRequest],
    ) -> impl Iterator<Item = &'b MergedPullRequest> {
        carriers.iter().copied().filter(|merged| {
            self.to.landings.iter().any(|landing| {
                landing.parent_count <= 1 && landing.oid.as_hex() == merged.merge_commit_oid
            })
        })
    }

    /// Changes whose own merge result is on the later branch, or was in a
    /// squashed or rebased release. Returns the steps that brought one.
    fn by_containment(
        &self,
        earlier: &mut [Earlier<'_>],
        carriers: &[&MergedPullRequest],
        carrier_numbers: &HashSet<u64>,
        reads: &mut Reads<'_>,
    ) -> Result<HashSet<usize>, NotRead> {
        let mut explained = HashSet::new();
        let pull_request_at = |landing: &BranchLanding| {
            self.to
                .merged
                .iter()
                .find(|merged| merged.merge_commit_oid == landing.oid.as_hex())
        };
        let rewritten = self.rewritten(carriers).collect::<Vec<_>>();
        for change in earlier {
            let commit = &change.merged.merge_commit_oid;
            if reads.contains(commit, &self.to.tip)? {
                change.there = true;
                let (mut low, mut high) = (0, self.to.landings.len());
                while low < high {
                    let middle = low + (high - low) / 2;
                    if reads.contains(commit, self.to.landings[middle].oid.as_hex())? {
                        high = middle;
                    } else {
                        low = middle + 1;
                    }
                }
                let Some(landing) = self.to.landings.get(low) else {
                    continue;
                };
                if low == 0 && self.to.landings_truncated {
                    continue;
                }
                explained.insert(low);
                let brought_by = pull_request_at(landing);
                let released = brought_by.is_some_and(|by| carrier_numbers.contains(&by.number));
                change.arrival = Some(Arrival {
                    at: brought_by
                        .map_or(landing.committed_at_epoch_ms, |by| by.merged_at_epoch_ms),
                    class: Some(if released {
                        Class::Released
                    } else {
                        Class::SameCommits
                    }),
                    later_number: brought_by.map(|by| by.number),
                });
                continue;
            }
            for release in &rewritten {
                if release.merged_at_epoch_ms >= change.merged.merged_at_epoch_ms
                    && release.head_branch == self.from.name
                    && reads.contains(commit, &release.head_oid)?
                {
                    change.there = true;
                    change.arrival = Some(Arrival {
                        at: release.merged_at_epoch_ms,
                        class: Some(Class::Released),
                        later_number: Some(release.number),
                    });
                    break;
                }
            }
        }
        Ok(explained)
    }

    /// Reads what the pull requests are made of, only as far as it is needed.
    fn load(
        &self,
        earlier: &mut [Earlier<'_>],
        own: &[&MergedPullRequest],
        carriers: &[&MergedPullRequest],
        reads: &mut Reads<'_>,
    ) -> Result<bool, NotRead> {
        let mut wanted = own
            .iter()
            .copied()
            .chain(self.rewritten(carriers))
            .collect::<Vec<_>>();
        // Without a pull request to compare with there is nothing to match.
        if !own.is_empty() {
            wanted.extend(earlier.iter().map(|change| change.merged));
        }
        let asked = wanted
            .iter()
            .map(|merged| (merged.number, merged.head_oid.as_str(), true))
            .collect::<Vec<_>>();
        reads.load_facts(&asked);
        let mut incomplete = false;
        for merged in &wanted {
            // Asked by number: a head that moved after the merge changes
            // nothing about what merged.
            match reads.latest_facts(merged.number)? {
                Some(facts) => {
                    if let Some(commits) = landed_commits(&facts) {
                        self.landed
                            .borrow_mut()
                            .insert(merged.number, (merged.merge_commit_oid.clone(), commits));
                    }
                }
                None => incomplete = true,
            }
        }
        if !own.is_empty() {
            for change in earlier {
                change.facts = reads.latest_facts(change.merged.number)?;
            }
        }
        Ok(incomplete)
    }

    /// Pull requests of their own: what they are, strongest evidence first,
    /// every one by its code before any by its ticket.
    fn by_evidence(
        &self,
        earlier: &mut [Earlier<'_>],
        own: &[&MergedPullRequest],
        units: &mut Vec<Unit>,
        reads: &mut Reads<'_>,
    ) -> Result<bool, NotRead> {
        let firsts = earlier
            .iter()
            .map(|change| FirstChange {
                task_id: None,
                number: change.merged.number,
                head_oid: None,
                merged: true,
            })
            .collect::<Vec<_>>();
        let facts = earlier
            .iter_mut()
            .map(|change| change.facts.take())
            .collect::<Vec<_>>();
        let mut incomplete = false;
        let mut by_ticket = Vec::new();
        for second in own {
            let Some(second_facts) = reads.latest_facts(second.number)? else {
                incomplete = true;
                units.push(unit(second, Class::NotFound, None));
                continue;
            };
            let possible = firsts
                .iter()
                .zip(&facts)
                .zip(earlier.iter())
                .filter(|(_, change)| change.merged.merged_at_epoch_ms <= second.merged_at_epoch_ms)
                .filter_map(|((first, facts), _)| Some((first, facts.as_ref()?)))
                .collect::<Vec<_>>();
            let numbers = |of: &[(&FirstChange, &ChangePullRequestFacts)]| {
                of.iter().map(|(first, _)| first.number).collect::<Vec<_>>()
            };
            let same = possible
                .iter()
                .filter(|(_, first)| same_commits(first, &second_facts))
                .copied()
                .collect::<Vec<_>>();
            let (class, found) = if same.is_empty() {
                match by_code(&possible, &second_facts, reads)? {
                    ByCode::Joined(matches) => {
                        let whole = matches.iter().all(|(_, (_, whole))| *whole);
                        let firsts = matches.iter().map(|(first, _)| *first).collect::<Vec<_>>();
                        let class = if whole {
                            Class::SameCode
                        } else {
                            Class::Picked
                        };
                        (class, numbers(&firsts))
                    }
                    ByCode::Several(firsts) => (Class::SameCode, numbers(&firsts)),
                    ByCode::None => {
                        by_ticket.push((*second, second_facts, possible));
                        continue;
                    }
                }
            } else {
                (Class::SameCommits, numbers(&same))
            };
            units.push(unit(second, class, found.first().copied()));
            arrive(earlier, &found, second);
        }
        for (second, second_facts, possible) in by_ticket {
            let keys = ticket_keys(&second_facts);
            let mut same = possible;
            same.retain(|(_, first)| {
                !is_revert(&second_facts) && !keys.is_disjoint(&ticket_keys(first))
            });
            // Prefer the ones nothing else has brought yet.
            let waiting = same
                .iter()
                .filter(|(first, _)| {
                    earlier.iter().any(|change| {
                        change.merged.number == first.number
                            && change
                                .arrival
                                .is_none_or(|arrival| arrival.at > second.merged_at_epoch_ms)
                    })
                })
                .copied()
                .collect::<Vec<_>>();
            if !waiting.is_empty() {
                same = waiting;
            }
            let class = match same.as_slice() {
                [] => Class::NotFound,
                [(_, first)] => match proven(first, &second_facts, reads)? {
                    Some((_, true)) => Class::SameCode,
                    Some((ChangePullRequestMatch::Trailer, false)) => Class::Picked,
                    _ => Class::SameTicket,
                },
                _ => Class::SameTicket,
            };
            let found = same
                .iter()
                .map(|(first, _)| first.number)
                .collect::<Vec<_>>();
            units.push(unit(second, class, found.first().copied()));
            arrive(earlier, &found, second);
        }
        for (change, facts) in earlier.iter_mut().zip(facts) {
            change.facts = facts;
        }
        Ok(incomplete)
    }

    /// What is on the later branch, came with no pull request, and brought no
    /// earlier change by its merge.
    fn direct_pushes(
        &self,
        earlier: &mut [Earlier<'_>],
        explained: &HashSet<usize>,
        units: &mut Vec<Unit>,
        reads: &mut Reads<'_>,
    ) -> Result<(), NotRead> {
        let landings = &self.to.landings;
        let mut known = explained.clone();
        let mut previous = None;
        for merged in &self.to.merged {
            let Some(at) = landings
                .iter()
                .position(|landing| landing.oid.as_hex() == merged.merge_commit_oid)
            else {
                continue;
            };
            let commits = if landings[at].parent_count > 1 {
                1
            } else {
                match self.landed.borrow().get(&merged.number) {
                    Some((_, commits)) => *commits,
                    // A rebase of more commits than were read: up to the
                    // pull request before it.
                    None => at - previous.map_or(0, |before| at.min(before + 1)) + 1,
                }
            };
            known.extend((at + 1).saturating_sub(commits)..=at);
            previous = Some(at);
        }
        // Both branches have it, so it travelled nowhere: the history from
        // before they parted, or an earlier branch moved forward to this one.
        let shared = self
            .from
            .landings
            .iter()
            .map(|landing| landing.oid.as_hex())
            .collect::<HashSet<_>>();
        for (at, landing) in landings.iter().enumerate() {
            if known.contains(&at)
                || landing.committed_at_epoch_ms < self.since
                || shared.contains(landing.oid.as_hex())
            {
                continue;
            }
            let change = self.pushed_change(earlier, landing, reads)?;
            let earlier_number = change.map(|index| earlier[index].merged.number);
            units.push(Unit {
                class: Class::DirectPush,
                at: landing.committed_at_epoch_ms,
                earlier_number,
                later_number: None,
            });
            if let Some(index) = change {
                earlier[index].there = true;
                earlier[index].arrival = Some(Arrival {
                    at: landing.committed_at_epoch_ms,
                    class: None,
                    later_number: None,
                });
            }
        }
        Ok(())
    }

    /// The missing change a pushed commit is: named by its trailer, the same
    /// first line with the same patch, or the same ticket.
    fn pushed_change(
        &self,
        earlier: &[Earlier<'_>],
        landing: &BranchLanding,
        reads: &mut Reads<'_>,
    ) -> Result<Option<usize>, NotRead> {
        let (headline, picked_from, reverts) =
            change_commit_message(&String::from_utf8_lossy(&landing.message));
        if reverts {
            return Ok(None);
        }
        let missing = || {
            earlier
                .iter()
                .enumerate()
                .filter(|(_, change)| !change.there)
        };
        let named = missing().find(|(_, change)| {
            picked_from.contains(&change.merged.merge_commit_oid)
                || change.facts.as_ref().is_some_and(|facts| {
                    facts
                        .commits
                        .iter()
                        .any(|commit| picked_from.contains(&commit.oid))
                })
        });
        if let Some((index, _)) = named {
            return Ok(Some(index));
        }
        for (index, change) in missing() {
            let first = self
                .from
                .landings
                .iter()
                .find(|first| first.oid.as_hex() == change.merged.merge_commit_oid);
            let alike = first.is_some_and(|first| {
                first.parent_count <= 1
                    && change_commit_message(&String::from_utf8_lossy(&first.message)).0 == headline
            });
            if alike {
                let mut patch =
                    |oid: &str| reads.patch_id(&ChangeDiffOf::Commit(oid.to_owned()), oid);
                let pushed = patch(landing.oid.as_hex())?;
                if pushed.is_some() && pushed == patch(&change.merged.merge_commit_oid)? {
                    return Ok(Some(index));
                }
            }
        }
        let keys = tickets_in(&headline);
        Ok(missing()
            .find(|(_, change)| !keys.is_disjoint(&tickets_in(&change.merged.head_branch)))
            .map(|(index, _)| index))
    }
}

fn unit(second: &MergedPullRequest, class: Class, earlier_number: Option<u64>) -> Unit {
    Unit {
        class,
        at: second.merged_at_epoch_ms,
        earlier_number,
        later_number: Some(second.number),
    }
}

/// `second` brought these, unless something else already had.
fn arrive(earlier: &mut [Earlier<'_>], numbers: &[u64], second: &MergedPullRequest) {
    for change in earlier
        .iter_mut()
        .filter(|change| numbers.contains(&change.merged.number))
    {
        change.there = true;
        if change
            .arrival
            .is_none_or(|arrival| arrival.at > second.merged_at_epoch_ms)
        {
            change.arrival = Some(Arrival {
                at: second.merged_at_epoch_ms,
                class: None,
                later_number: Some(second.number),
            });
        }
    }
}

/// Of sorted values: the smallest that at least `percent` of them reach.
fn percentile(sorted: &[u64], percent: usize) -> Option<u64> {
    let rank = (sorted.len() * percent).div_ceil(100).max(1);
    sorted.get(rank - 1).copied()
}

#[cfg(test)]
mod tests {
    use super::percentile;

    #[test]
    fn a_percentile_is_one_of_the_values() {
        assert_eq!(percentile(&[], 50), None);
        assert_eq!(percentile(&[7], 90), Some(7));
        let ten = (1..=10).collect::<Vec<_>>();
        assert_eq!(
            (percentile(&ten, 50), percentile(&ten, 90)),
            (Some(5), Some(9))
        );
    }
}
