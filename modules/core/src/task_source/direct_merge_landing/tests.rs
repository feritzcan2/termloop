use std::cell::RefCell;
use std::collections::HashSet;

use serde_json::{Value, json};
use termloop_providers::{
    CommitComparison, FollowedPullRequestState, MergedPullRequest, ProviderFailure,
    TrackedBranchMerges,
};
use termloop_store::Store;

use super::*;
use crate::companion_integrations::playbook_runtime::exits::tests::{Walk, step};
use crate::companion_integrations::playbook_runtime::lines::tests::day;
use crate::companion_integrations::playbook_runtime::tests::HEAD_A;
use crate::task_source::TaskSourceFailure;
use crate::task_source::pull_request_landing::{
    MAX_CONTAINMENT_CHECKS_PER_REFRESH, PullRequestLandingObservation, observe_landings,
};

/// The commit pull request `number` landed as on the first branch.
fn commit(number: u64) -> String {
    format!("{number:040x}")
}

fn head(label: char) -> String {
    label.to_string().repeat(40)
}

/// A host with a history: each head and the pull requests whose commits it
/// contains.
#[derive(Default)]
struct Host {
    /// `(number, base branch, merged at)`.
    merged: Vec<(u64, &'static str, u64)>,
    carriers: Vec<MergedPullRequest>,
    heads: Vec<(&'static str, char, u64)>,
    contents: Vec<(char, Vec<u64>)>,
    listing_fails: bool,
    heads_fail: bool,
    compare_fails: bool,
    head_calls: RefCell<u32>,
    compared: RefCell<Vec<(String, String)>>,
}

impl Host {
    fn asked(&self) -> usize {
        self.compared.borrow().len()
    }

    fn stands(&mut self, branch: &'static str, label: char, at: u64, holds: &[u64]) {
        self.heads.retain(|(known, ..)| *known != branch);
        self.heads.push((branch, label, at));
        self.contents.push((label, holds.to_vec()));
    }
}

fn merged(number: u64, base: &str, from: &str, commit: String, at: u64) -> MergedPullRequest {
    MergedPullRequest {
        number,
        base_branch: base.into(),
        head_branch: from.into(),
        cross_repository: false,
        head_repository: "acme/widgets".into(),
        head_oid: if from == "main" {
            head('c')
        } else {
            HEAD_A.into()
        },
        merge_commit_oid: commit,
        merged_at_epoch_ms: at,
        opened_by: None,
    }
}

impl PullRequestLandingHost for Host {
    fn merges(
        &self,
        _repository: &GitHubRepository,
        _base_branches: &[String],
        numbers: &[u64],
    ) -> Result<TrackedBranchMerges, ProviderFailure> {
        if self.listing_fails {
            return Err(ProviderFailure::Offline);
        }
        Ok(TrackedBranchMerges {
            merged: self.carriers.clone(),
            followed: self
                .merged
                .iter()
                .filter(|(number, ..)| numbers.contains(number))
                .map(|(number, base, at)| {
                    let merged = merged(*number, base, "feature/x", commit(*number), *at);
                    (*number, FollowedPullRequestState::Merged(merged))
                })
                .collect(),
        })
    }

    fn compare(
        &self,
        _repository: &GitHubRepository,
        base: &str,
        head_oid: &str,
    ) -> Result<CommitComparison, ProviderFailure> {
        self.compared
            .borrow_mut()
            .push((base.into(), head_oid.into()));
        if self.compare_fails {
            return Err(ProviderFailure::Offline);
        }
        let contained = self.contents.iter().any(|(label, holds)| {
            head(*label) == head_oid && holds.iter().any(|number| commit(*number) == base)
        });
        Ok(if contained {
            CommitComparison::Ahead
        } else {
            CommitComparison::Diverged
        })
    }

    fn branch_heads(
        &self,
        _repository: &GitHubRepository,
        branches: &[String],
    ) -> Result<Vec<BranchHead>, ProviderFailure> {
        *self.head_calls.borrow_mut() += 1;
        if self.heads_fail {
            return Err(ProviderFailure::RateLimited);
        }
        Ok(branches
            .iter()
            .filter_map(|branch| {
                let (_, label, at) = self.heads.iter().find(|(known, ..)| known == branch)?;
                Some(BranchHead {
                    branch: branch.clone(),
                    oid: head(*label),
                    committed_at_epoch_ms: *at,
                })
            })
            .collect())
    }
}

fn repository() -> GitHubRepository {
    GitHubRepository {
        owner: "acme".into(),
        name: "widgets".into(),
    }
}

fn change(number: u64, landings: Vec<TaskLanding>) -> FollowedTaskChange {
    FollowedTaskChange {
        task_id: format!("task-{number}"),
        number,
        repository: "acme/widgets".into(),
        closed_unmerged: false,
        head_oid: None,
        landings,
        not_carried: vec![],
        needs_developer: false,
    }
}

fn on(number: u64, branch: &str, at: u64) -> TaskLanding {
    TaskLanding {
        task_id: format!("task-{number}"),
        branch: branch.into(),
        commit_oid: commit(number),
        pull_request_number: Some(number),
        landed_at_epoch_ms: at,
        before_followed: false,
    }
}

/// The source of several refreshes without a runtime: what one learned is
/// known to the next.
struct Followed {
    tracked: Vec<String>,
    changes: Vec<FollowedTaskChange>,
    plan: DirectMergePlan,
    rounds: usize,
}

impl Followed {
    fn new(tracked: &[&str], changes: Vec<FollowedTaskChange>) -> Self {
        Self {
            tracked: tracked.iter().map(|name| (*name).to_owned()).collect(),
            changes,
            plan: DirectMergePlan {
                source_id: "pr-source".into(),
                starts: vec![],
                absences: vec![],
            },
            rounds: 0,
        }
    }

    fn refresh(&mut self, host: &Host, now: u64) -> PullRequestLandingObservation {
        self.rounds += 1;
        let seen = observe_landings(
            host,
            &repository(),
            &self.tracked,
            &self.changes,
            &HashSet::new(),
            self.rounds,
            Some((&self.plan, now)),
        );
        for landing in &seen.landings {
            self.changes
                .iter_mut()
                .find(|change| change.task_id == landing.task_id)
                .unwrap()
                .landings
                .push(landing.clone());
        }
        self.plan.starts.extend(seen.direct_merge_starts.clone());
        for absence in &seen.direct_merge_absences {
            self.plan
                .absences
                .retain(|known| known.task_id != absence.task_id || known.branch != absence.branch);
            self.plan.absences.push(absence.clone());
        }
        seen
    }
}

#[test]
fn a_merge_commit_and_a_fast_forward_both_bring_a_change_on() {
    // A merge commit is made now; a fast-forward moves the branch to a commit
    // that is as old as the change's own merge, or older.
    for (committed_at, landed_at) in [(5_000, 5_000), (900, 2_001)] {
        let mut host = Host {
            merged: vec![(7, "main", 1_500)],
            ..Default::default()
        };
        host.stands("master", 'a', 500, &[]);
        let mut followed = Followed::new(&["main", "master"], vec![change(7, vec![])]);
        // Not there yet: the pull request itself merged into the first branch.
        let seen = followed.refresh(&host, 2_000);
        assert_eq!(seen.landings, [on(7, "main", 1_500)]);
        assert_eq!(seen.direct_merge_absences.len(), 1);
        // The same head is not asked about again.
        assert_eq!(followed.refresh(&host, 3_000), Default::default());
        assert_eq!(host.asked(), 1);

        host.stands("master", 'b', committed_at, &[7]);
        let seen = followed.refresh(&host, 6_000);
        assert_eq!(
            seen.landings,
            [TaskLanding {
                branch: "master".into(),
                commit_oid: head('b'),
                pull_request_number: None,
                landed_at_epoch_ms: landed_at,
                ..on(7, "main", 0)
            }]
        );
        assert_eq!(host.compared.borrow()[1], (commit(7), head('b')));
        // Then nothing is left to ask, not even where the branch stands.
        let calls = *host.head_calls.borrow();
        assert_eq!(followed.refresh(&host, 7_000), Default::default());
        assert_eq!((*host.head_calls.borrow(), host.asked()), (calls, 2));
    }
}

#[test]
fn a_change_missing_from_one_head_is_asked_about_at_the_next() {
    let mut host = Host::default();
    host.stands("master", 'a', 500, &[]);
    let mut followed = Followed::new(
        &["main", "master"],
        vec![change(7, vec![on(7, "main", 1_500)])],
    );
    for (label, now) in [('a', 2_000), ('b', 3_000), ('d', 4_000)] {
        host.stands("master", label, now, &[]);
        let seen = followed.refresh(&host, now);
        assert!(seen.landings.is_empty());
        assert_eq!(seen.direct_merge_absences[0].head_oid, head(label));
    }
    host.stands("master", 'e', 5_000, &[7]);
    assert_eq!(followed.refresh(&host, 5_500).landings.len(), 1);
    assert_eq!(host.asked(), 4);
}

#[test]
fn what_was_there_at_the_start_is_told_apart_even_when_it_is_asked_late() {
    // More changes than one refresh may ask about are waiting at the start.
    let count = MAX_CONTAINMENT_CHECKS_PER_REFRESH as u64 + 5;
    let numbers = (1..=count).collect::<Vec<_>>();
    let mut host = Host::default();
    host.stands("master", 'a', 800, &numbers[..10]);
    let mut followed = Followed::new(
        &["main", "master"],
        numbers
            .iter()
            .map(|number| change(*number, vec![on(*number, "main", 100 + number)]))
            .collect(),
    );
    followed.refresh(&host, 1_000);
    // The branch moves on with everything before the rest was asked about.
    host.stands("master", 'b', 1_500, &numbers);
    for now in [2_000, 3_000, 4_000] {
        followed.refresh(&host, now);
    }
    for (number, change) in numbers.iter().zip(&followed.changes) {
        let landing = change.landings.last().unwrap();
        assert_eq!(landing.branch, "master", "{number}");
        assert_eq!(landing.before_followed, *number <= 10, "{number}");
        assert_eq!(
            landing.landed_at_epoch_ms > 1_000,
            *number > 10,
            "{number}: {landing:?}"
        );
    }
}

#[test]
fn questions_are_bounded_newest_first_and_old_changes_get_their_turn() {
    let count = 3 * MAX_CONTAINMENT_CHECKS_PER_REFRESH as u64;
    let mut host = Host::default();
    host.stands("master", 'a', 500, &[]);
    // All of them reached the first branch after the start.
    let mut followed = Followed::new(&["main", "master"], vec![]);
    followed.refresh(&host, 1_000);
    followed.changes = (1..=count)
        .map(|number| change(number, vec![on(number, "main", 2_000 + number)]))
        .collect();
    // The branch moves before every refresh.
    let mut asked = HashSet::new();
    for (round, label) in "bdef0123".chars().enumerate() {
        host.compared.borrow_mut().clear();
        host.stands("master", label, 3_000, &[]);
        followed.refresh(&host, 10_000 + round as u64);
        let compared = host.compared.borrow();
        assert_eq!(compared.len(), MAX_CONTAINMENT_CHECKS_PER_REFRESH);
        assert_eq!(compared[0].0, commit(count));
        asked.extend(compared.iter().map(|(commit, _)| commit.clone()));
    }
    assert_eq!(asked.len() as u64, count);
}

#[test]
fn a_failed_question_records_nothing_and_is_asked_again() {
    let changes = || vec![change(7, vec![on(7, "main", 1_500)])];
    for (listing_fails, heads_fail, compare_fails) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let mut host = Host {
            listing_fails,
            heads_fail,
            compare_fails,
            ..Default::default()
        };
        host.stands("master", 'a', 500, &[]);
        let mut followed = Followed::new(&["main", "master"], changes());
        let seen = followed.refresh(&host, 1_000);
        assert!(seen.failure.is_some());
        assert!(seen.landings.is_empty() && seen.direct_merge_absences.is_empty());
        assert_eq!(seen.direct_merge_starts.is_empty(), !compare_fails);
        if heads_fail {
            assert_eq!(seen.failure, Some(TaskSourceFailure::RateLimited));
        }

        (host.listing_fails, host.heads_fail, host.compare_fails) = (false, false, false);
        host.stands("master", 'b', 2_000, &[7]);
        assert_eq!(followed.refresh(&host, 2_500).landings.len(), 1);
    }
}

#[test]
fn a_pull_request_that_carries_the_change_wins_and_is_waited_for() {
    let mut host = Host {
        carriers: vec![merged(9, "master", "main", head('9'), 2_000)],
        ..Default::default()
    };
    // The merge of pull request 9 is the head, and holds the change too.
    host.stands("master", '9', 2_000, &[7]);
    host.contents.push(('c', vec![7]));
    let changes = || vec![change(7, vec![on(7, "main", 1_500)])];
    let seen = Followed::new(&["main", "master"], changes()).refresh(&host, 3_000);
    assert_eq!(seen.landings.len(), 1);
    assert_eq!(seen.landings[0].pull_request_number, Some(9));
    // While that is not answered, a direct merge is not claimed.
    host.compare_fails = true;
    host.compared.borrow_mut().clear();
    let seen = Followed::new(&["main", "master"], changes()).refresh(&host, 3_000);
    assert!(seen.landings.is_empty());
    assert_eq!(host.asked(), 1);
}

#[test]
fn a_change_goes_through_two_direct_merges_in_one_refresh() {
    let mut host = Host::default();
    host.stands("staging", 'a', 500, &[]);
    host.stands("master", 'b', 500, &[]);
    let mut followed = Followed::new(
        &["main", "staging", "master"],
        vec![change(7, vec![on(7, "main", 1_500)])],
    );
    followed.refresh(&host, 1_000);
    // `staging` moved on after `master` took it, so `master` never holds the
    // head the change was found in there.
    host.stands("staging", 'd', 3_000, &[7]);
    host.stands("master", 'e', 2_500, &[7]);
    let seen = followed.refresh(&host, 4_000);
    let reached = seen
        .landings
        .iter()
        .map(|landing| (landing.branch.as_str(), landing.commit_oid.clone()))
        .collect::<Vec<_>>();
    assert_eq!(reached, [("staging", head('d')), ("master", head('e'))]);
}

// Through the runtime.

fn reached(branch: &str) -> Value {
    let mut reached = step(&format!("on-{branch}"), json!({}));
    reached["deterministicCheck"] = json!({"kind": "changeReachedBranch", "baseBranch": branch});
    reached
}

fn steps() -> Value {
    json!([
        step("review", json!({})),
        reached("main"),
        step("verify-main", json!({})),
        reached("master"),
        step("verify-master", json!({})),
    ])
}

fn choose(walk: &mut Walk, path: Value) {
    walk.save(
        steps(),
        json!({"independentLines": true, "changePath": path}),
    )
    .unwrap();
}

fn source(walk: &Walk) -> TaskSourceConfiguration {
    walk.runtime
        .task_source_view_by_id("pr-source")
        .unwrap()
        .configuration
}

fn refresh(walk: &mut Walk, host: &Host) {
    walk.now += 1_000;
    let source = source(walk);
    let plan = walk.runtime.direct_merge_plan(&source);
    let seen = observe_landings(
        host,
        &repository(),
        &source.tracked_branches,
        &walk.runtime.followed_task_changes(&source),
        &HashSet::new(),
        0,
        plan.as_ref().map(|plan| (plan, walk.now)),
    );
    let now = walk.now;
    walk.runtime
        .apply_pull_request_landings(&source, Some(seen), &HashSet::new(), now)
        .unwrap();
}

fn line_of_master(walk: &Walk) -> String {
    walk.view()["taskLines"][0]["lines"][2]["state"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn landed(walk: &Walk) -> Vec<TaskLanding> {
    walk.runtime.task_landings("pr-task")
}

fn walk_with(path: Value) -> (Walk, Host) {
    let mut walk = Walk::new(steps());
    let known = source(&walk);
    let revision = walk.runtime.state_revision();
    walk.runtime
        .update_pull_request_task_source(
            "pr-source",
            known.name.clone(),
            true,
            vec!["main".into(), "master".into()],
            "review",
            5,
            300,
            known.generation,
            revision,
            40,
            None,
            None,
        )
        .unwrap();
    choose(&mut walk, path);
    let mut host = Host {
        merged: vec![(7, "main", walk.now + 500)],
        ..Default::default()
    };
    host.stands("master", 'a', 500, &[]);
    (walk, host)
}

#[test]
fn a_direct_merge_starts_the_line_and_is_told_as_one() {
    let (mut walk, mut host) = walk_with(json!("directMerge"));
    refresh(&mut walk, &host);
    assert_eq!(landed(&walk).len(), 1);
    assert_eq!(line_of_master(&walk), "notStarted");

    // A restart keeps the answer, so the same head is not asked about again.
    let state = walk.root.join("state.json");
    let store = Store::open(&state).unwrap();
    assert_eq!(store.direct_merge_starts().len(), 1);
    assert_eq!(store.direct_merge_absences()[0].head_oid, head('a'));
    walk.runtime.store = store;
    refresh(&mut walk, &host);
    assert_eq!(host.asked(), 1);

    // A fast-forward to a commit older than everything here.
    host.stands("master", 'b', 600, &[7]);
    refresh(&mut walk, &host);
    let landings = landed(&walk);
    assert_eq!(landings[1].pull_request_number, None);
    assert!(!landings[1].before_followed);
    assert!(walk.runtime.store.direct_merge_absences().is_empty());
    let task = walk
        .runtime
        .store
        .tasks()
        .iter()
        .find(|task| task.id == "pr-task")
        .unwrap()
        .clone();
    let projected = walk.runtime.task_projection(&task).unwrap();
    assert_eq!(
        projected["pull_request_landings"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        projected["direct_merge_landings"],
        json!([{
            "branch": "master",
            "commit_oid": head('b'),
            "short_oid": "bbbbbbb",
            "landed_at_epoch_ms": landings[1].landed_at_epoch_ms,
        }])
    );

    // The step that waits for the branch says so, and the next one is asked.
    assert_eq!(
        day(&mut walk, &[]),
        ["pr-task verify-main", "pr-task verify-master"]
    );
    assert_eq!(line_of_master(&walk), "at");
    let answers = walk.runtime.store.playbook_step_progress();
    let said = answers
        .iter()
        .find(|answer| answer.milestone_id == "on-master")
        .unwrap();
    assert_eq!(
        said.evidence,
        "Reached master by a direct merge: bbbbbbb contains the change of PR #7."
    );
    let restarted = Store::open(&state).unwrap();
    assert_eq!(restarted.task_landings().len(), 2);
}

#[test]
fn what_was_on_the_branch_before_the_path_was_chosen_does_not_walk_its_line() {
    let (mut walk, mut host) = walk_with(Value::Null);
    refresh(&mut walk, &host);
    // Merged directly while no path was set: nobody asks.
    let now = walk.now;
    host.stands("master", 'b', now, &[7]);
    refresh(&mut walk, &host);
    assert_eq!((host.asked(), *host.head_calls.borrow()), (0, 0));
    assert_eq!(landed(&walk).len(), 1);

    choose(&mut walk, json!("directMerge"));
    refresh(&mut walk, &host);
    assert!(landed(&walk)[1].before_followed);
    assert_eq!(line_of_master(&walk), "notFollowed");
    // Another path later does not wake it up either.
    choose(&mut walk, json!("releasePullRequest"));
    refresh(&mut walk, &host);
    assert!(walk.runtime.store.direct_merge_starts().is_empty());
    assert_eq!(line_of_master(&walk), "notFollowed");
}

#[test]
fn every_other_path_asks_nothing_new() {
    for path in [
        Value::Null,
        json!("singleBranch"),
        json!("releasePullRequest"),
        json!("pullRequestPerChange"),
    ] {
        let (mut walk, mut host) = walk_with(path);
        host.stands("master", 'b', 600, &[7]);
        refresh(&mut walk, &host);
        refresh(&mut walk, &host);
        assert_eq!(landed(&walk).len(), 1);
        assert_eq!((host.asked(), *host.head_calls.borrow()), (0, 0));
        assert!(walk.runtime.store.direct_merge_starts().is_empty());
    }
}

#[test]
fn an_answer_that_comes_after_the_path_was_changed_is_dropped() {
    let (mut walk, mut host) = walk_with(json!("directMerge"));
    refresh(&mut walk, &host);
    host.stands("master", 'b', 600, &[7]);
    let source = source(&walk);
    let plan = walk.runtime.direct_merge_plan(&source).unwrap();
    let seen = observe_landings(
        &host,
        &repository(),
        &source.tracked_branches,
        &walk.runtime.followed_task_changes(&source),
        &HashSet::new(),
        0,
        Some((&plan, walk.now)),
    );
    assert_eq!(seen.landings.len(), 1);
    choose(&mut walk, Value::Null);
    let now = walk.now;
    walk.runtime
        .apply_pull_request_landings(&source, Some(seen), &HashSet::new(), now)
        .unwrap();
    assert_eq!(landed(&walk).len(), 1);
    assert!(walk.runtime.store.direct_merge_absences().is_empty());
}
