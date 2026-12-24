use std::cell::RefCell;
use std::collections::HashMap;

use super::*;
use crate::task_source::pull_request::pull_request_candidates;
use crate::task_source::pull_request::tests::{Fixture, tracked};
use crate::task_source::{TaskSourceObservation, TaskSourceRefreshOutcome};
use termloop_providers::{PullRequestAuthorAssociation, TrackedBranchPullRequestList};

const ROOT: &str = "/repository";

/// A distinct full lowercase commit id per label.
fn oid(label: char) -> String {
    format!("{:02x}", label as u8).repeat(20)
}

fn repository() -> GitHubRepository {
    GitHubRepository {
        owner: "acme".into(),
        name: "widgets".into(),
    }
}

fn branches(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn merged(
    number: u64,
    base: &str,
    head: &str,
    head_oid: char,
    merge_oid: char,
    at: u64,
) -> MergedPullRequest {
    MergedPullRequest {
        number,
        base_branch: base.into(),
        head_branch: head.into(),
        cross_repository: false,
        head_repository: "acme/widgets".into(),
        merge_commit_oid: oid(merge_oid),
        head_oid: oid(head_oid),
        merged_at_epoch_ms: at,
        opened_by: None,
    }
}

fn landing(task_id: &str, branch: &str, commit: char, number: u64, at: u64) -> TaskLanding {
    TaskLanding {
        task_id: task_id.into(),
        branch: branch.into(),
        commit_oid: oid(commit),
        pull_request_number: Some(number),
        landed_at_epoch_ms: at,
        before_followed: false,
    }
}

fn followed(task_id: &str, number: u64, landings: Vec<TaskLanding>) -> FollowedTaskChange {
    FollowedTaskChange {
        task_id: task_id.into(),
        number,
        repository: "acme/widgets".into(),
        closed_unmerged: false,
        head_oid: None,
        landings,
        not_carried: vec![],
        needs_developer: false,
    }
}

/// Answers from fixed tables and records every question.
#[derive(Default)]
struct FakeHost {
    merged: Vec<MergedPullRequest>,
    followed: Vec<(u64, FollowedPullRequestState)>,
    merges_failure: Option<ProviderFailure>,
    /// `(base, head)` → answer. Anything missing is a provider failure.
    comparisons: HashMap<(String, String), CommitComparison>,
    merge_calls: RefCell<Vec<Vec<u64>>>,
    compare_calls: RefCell<Vec<(String, String)>>,
}

impl FakeHost {
    fn contains(mut self, base: char, head: char, answer: CommitComparison) -> Self {
        self.comparisons.insert((oid(base), oid(head)), answer);
        self
    }
}

impl PullRequestLandingHost for FakeHost {
    fn merges(
        &self,
        _repository: &GitHubRepository,
        _base_branches: &[String],
        numbers: &[u64],
    ) -> Result<TrackedBranchMerges, ProviderFailure> {
        self.merge_calls.borrow_mut().push(numbers.to_vec());
        if let Some(failure) = self.merges_failure {
            return Err(failure);
        }
        Ok(TrackedBranchMerges {
            merged: self.merged.clone(),
            followed: self
                .followed
                .iter()
                .filter(|(number, _)| numbers.contains(number))
                .cloned()
                .collect(),
        })
    }

    fn compare(
        &self,
        _repository: &GitHubRepository,
        base: &str,
        head: &str,
    ) -> Result<CommitComparison, ProviderFailure> {
        self.compare_calls
            .borrow_mut()
            .push((base.to_owned(), head.to_owned()));
        self.comparisons
            .get(&(base.to_owned(), head.to_owned()))
            .copied()
            .ok_or(ProviderFailure::Offline)
    }
}

fn observe(
    host: &FakeHost,
    tracked: &[&str],
    tasks: &[FollowedTaskChange],
) -> PullRequestLandingObservation {
    observe_landings(
        host,
        &repository(),
        &branches(tracked),
        tasks,
        &HashSet::new(),
        0,
        None,
    )
}

#[test]
fn an_own_merge_lands_at_the_hosts_merge_result_for_every_merge_type() {
    // Merge commit, squash, and rebase: the head commit is never the
    // landing; the host's merge result on the base branch is.
    let host = FakeHost {
        followed: vec![
            (
                1,
                FollowedPullRequestState::Merged(merged(
                    1,
                    "development",
                    "feature/1",
                    'a',
                    'b',
                    10,
                )),
            ),
            (
                2,
                FollowedPullRequestState::Merged(merged(
                    2,
                    "development",
                    "feature/2",
                    'c',
                    'd',
                    20,
                )),
            ),
            (
                3,
                FollowedPullRequestState::Merged(merged(3, "master", "hotfix/3", 'e', 'f', 30)),
            ),
        ],
        ..Default::default()
    };
    let observed = observe(
        &host,
        &["development", "master"],
        &[
            followed("task-merge", 1, vec![]),
            followed("task-squash", 2, vec![]),
            followed("task-hotfix", 3, vec![]),
        ],
    );
    assert_eq!(
        observed.landings,
        vec![
            landing("task-merge", "development", 'b', 1, 10),
            landing("task-squash", "development", 'd', 2, 20),
            // A direct pull request to a later branch lands there.
            landing("task-hotfix", "master", 'f', 3, 30),
        ]
    );
    assert!(host.compare_calls.borrow().is_empty());
    assert_eq!(observed.failure, None);
}

#[test]
fn an_own_merge_reports_a_head_other_than_the_one_the_task_records() {
    let reviewed = |task_id: &str, number: u64, head: char| FollowedTaskChange {
        head_oid: Some(oid(head)),
        ..followed(task_id, number, vec![])
    };
    let host = FakeHost {
        followed: vec![
            (
                1,
                FollowedPullRequestState::Merged(merged(
                    1,
                    "development",
                    "feature/1",
                    'a',
                    'm',
                    10,
                )),
            ),
            (
                2,
                FollowedPullRequestState::Merged(merged(
                    2,
                    "development",
                    "feature/2",
                    'c',
                    'n',
                    20,
                )),
            ),
            (
                3,
                FollowedPullRequestState::Merged(merged(
                    3,
                    "development",
                    "feature/3",
                    'e',
                    'o',
                    30,
                )),
            ),
        ],
        // A carrier promotes the change; its head is never the Task's head.
        merged: vec![merged(9, "master", "development", 'z', 'p', 40)],
        ..Default::default()
    }
    .contains('m', 'z', CommitComparison::Ahead)
    .contains('n', 'z', CommitComparison::Diverged)
    .contains('o', 'z', CommitComparison::Diverged);
    let observed = observe(
        &host,
        &["development", "master"],
        &[
            // Merged at the head it was reviewed at.
            reviewed("task-same", 1, 'a'),
            // A commit pushed and merged between two refreshes.
            reviewed("task-moved", 2, 'b'),
            // No head was ever known.
            followed("task-unknown", 3, vec![]),
        ],
    );
    assert_eq!(
        observed.merged_heads,
        vec![
            ("task-moved".to_owned(), oid('c')),
            ("task-unknown".to_owned(), oid('e')),
        ]
    );
    // Every merge still lands, whatever its head.
    assert_eq!(
        observed.landings,
        vec![
            landing("task-same", "development", 'm', 1, 10),
            landing("task-moved", "development", 'n', 2, 20),
            landing("task-unknown", "development", 'o', 3, 30),
            landing("task-same", "master", 'p', 9, 40),
        ]
    );
}

#[test]
fn a_carrier_lands_exactly_the_changes_its_head_contains() {
    // Carrier #50 (development -> master) merged at t=200 with head 'h'.
    let host = FakeHost {
        merged: vec![merged(50, "master", "development", 'h', 'm', 200)],
        ..Default::default()
    }
    .contains('a', 'h', CommitComparison::Ahead)
    .contains('b', 'h', CommitComparison::Diverged);
    let observed = observe(
        &host,
        &["development", "master"],
        &[
            followed(
                "task-in",
                1,
                vec![landing("task-in", "development", 'a', 1, 100)],
            ),
            followed(
                "task-out",
                2,
                vec![landing("task-out", "development", 'b', 2, 150)],
            ),
            // Merged to development after the carrier merged: never asked.
            followed(
                "task-late",
                3,
                vec![landing("task-late", "development", 'c', 3, 300)],
            ),
            // Already on master: never asked.
            followed(
                "task-there",
                4,
                vec![
                    landing("task-there", "development", 'd', 4, 50),
                    landing("task-there", "master", 'e', 40, 60),
                ],
            ),
        ],
    );
    assert_eq!(
        observed.landings,
        vec![landing("task-in", "master", 'm', 50, 200)]
    );
    assert_eq!(
        observed.carrier_decisions,
        vec![PullRequestCarrierDecision {
            task_id: "task-out".into(),
            base_branch: "master".into(),
            carrier_number: 50,
        }]
    );
    assert_eq!(
        *host.compare_calls.borrow(),
        vec![(oid('a'), oid('h')), (oid('b'), oid('h'))]
    );
}

#[test]
fn two_hops_inside_one_refresh_follow_the_change_to_the_last_branch() {
    let host = FakeHost {
        followed: vec![(
            1,
            FollowedPullRequestState::Merged(merged(1, "development", "feature/1", 'x', 'a', 100)),
        )],
        merged: vec![
            // Listed newest first; applied oldest first.
            merged(61, "production", "master", 'n', 'p', 300),
            merged(60, "master", "development", 'h', 'm', 200),
        ],
        ..Default::default()
    }
    .contains('a', 'h', CommitComparison::Identical)
    .contains('m', 'n', CommitComparison::Ahead);
    let observed = observe(
        &host,
        &["development", "master", "production"],
        &[followed("task-1", 1, vec![])],
    );
    assert_eq!(
        observed.landings,
        vec![
            landing("task-1", "development", 'a', 1, 100),
            landing("task-1", "master", 'm', 60, 200),
            landing("task-1", "production", 'p', 61, 300),
        ]
    );
}

#[test]
fn a_fork_or_a_branch_outside_the_tracked_set_is_never_a_carrier() {
    let mut fork = merged(70, "master", "development", 'h', 'm', 200);
    fork.cross_repository = true;
    fork.head_repository = "stranger/widgets".into();
    let mut same_name_elsewhere = merged(71, "master", "development", 'h', 'm', 200);
    same_name_elsewhere.head_repository = "acme/other".into();
    let untracked_head = merged(72, "master", "feature/x", 'h', 'm', 200);
    let host = FakeHost {
        merged: vec![fork, same_name_elsewhere, untracked_head],
        ..Default::default()
    }
    .contains('a', 'h', CommitComparison::Ahead);
    let observed = observe(
        &host,
        &["development", "master"],
        &[followed(
            "task-1",
            1,
            vec![landing("task-1", "development", 'a', 1, 100)],
        )],
    );
    assert!(observed.landings.is_empty());
    assert!(observed.carrier_decisions.is_empty());
    assert!(host.compare_calls.borrow().is_empty());
}

#[test]
fn a_provider_failure_records_nothing_and_holds_later_carriers() {
    let tasks = [followed(
        "task-1",
        1,
        vec![landing("task-1", "development", 'a', 1, 100)],
    )];
    let listing_down = FakeHost {
        merges_failure: Some(ProviderFailure::RateLimited),
        ..Default::default()
    };
    let observed = observe(&listing_down, &["development", "master"], &tasks);
    assert_eq!(observed.failure, Some(TaskSourceFailure::RateLimited));
    assert!(observed.landings.is_empty() && observed.carrier_decisions.is_empty());

    // The first carrier's question fails; the second carrier also carries
    // the change but must not land it ahead of the first.
    let compare_down = FakeHost {
        merged: vec![
            merged(60, "master", "development", 'h', 'm', 200),
            merged(61, "master", "development", 'i', 'n', 300),
        ],
        ..Default::default()
    }
    .contains('a', 'i', CommitComparison::Ahead);
    let observed = observe(&compare_down, &["development", "master"], &tasks);
    assert_eq!(
        observed.failure,
        Some(TaskSourceFailure::ProviderUnavailable)
    );
    assert!(observed.landings.is_empty());
    assert!(observed.carrier_decisions.is_empty());
    assert_eq!(compare_down.compare_calls.borrow().len(), 1);
}

#[test]
fn answered_pairs_are_never_asked_again_and_questions_are_bounded() {
    let mut task = followed(
        "task-1",
        1,
        vec![landing("task-1", "development", 'a', 1, 100)],
    );
    task.not_carried = vec![("master".into(), 60)];
    let host = FakeHost {
        merged: vec![merged(60, "master", "development", 'h', 'm', 200)],
        ..Default::default()
    };
    let observed = observe(&host, &["development", "master"], &[task]);
    assert!(host.compare_calls.borrow().is_empty());
    // Only what was listed anyway is told.
    assert_eq!(
        observed,
        PullRequestLandingObservation {
            merges: vec![TrackedMerge {
                base_branch: "master".into(),
                release: true,
                merged_at_epoch_ms: 200,
            }],
            ..Default::default()
        }
    );

    let tasks = (0..MAX_CONTAINMENT_CHECKS_PER_REFRESH + 5)
        .map(|index| {
            let id = format!("task-{index:02}");
            followed(
                &id,
                index as u64 + 1,
                vec![landing(&id, "development", 'a', 1, 100)],
            )
        })
        .collect::<Vec<_>>();
    let host = FakeHost {
        merged: vec![merged(60, "master", "development", 'h', 'm', 200)],
        ..Default::default()
    }
    .contains('a', 'h', CommitComparison::Behind);
    let observed = observe(&host, &["development", "master"], &tasks);
    assert_eq!(
        host.compare_calls.borrow().len(),
        MAX_CONTAINMENT_CHECKS_PER_REFRESH
    );
    assert_eq!(
        observed.carrier_decisions.len(),
        MAX_CONTAINMENT_CHECKS_PER_REFRESH
    );
}

#[test]
fn only_waiting_pull_requests_are_followed_and_nothing_is_asked_without_them() {
    let host = FakeHost::default();
    // Open, already-landed, and other repositories' pull requests are not
    // asked; with no landing to carry either, no request is made at all.
    let mut landed = followed("task-landed", 2, vec![]);
    landed.landings = vec![landing("task-landed", "development", 'a', 2, 10)];
    landed.repository = "acme/other".into();
    let mut elsewhere = followed("task-other-repository", 3, vec![]);
    elsewhere.repository = "acme/other".into();
    let observed = observe_landings(
        &host,
        &repository(),
        &branches(&["development"]),
        &[followed("task-open", 1, vec![]), landed, elsewhere],
        &HashSet::from([1]),
        0,
        None,
    );
    assert_eq!(observed, PullRequestLandingObservation::default());
    assert!(host.merge_calls.borrow().is_empty());

    let host = FakeHost {
        followed: vec![(4, FollowedPullRequestState::ClosedUnmerged)],
        ..Default::default()
    };
    let observed = observe(&host, &["development"], &[followed("task-4", 4, vec![])]);
    assert_eq!(observed.closed_unmerged, vec!["task-4".to_string()]);
    assert!(observed.landings.is_empty());
    assert_eq!(*host.merge_calls.borrow(), vec![vec![4]]);
}

#[test]
fn a_carrier_pull_request_is_never_a_candidate() {
    use PullRequestAuthorAssociation as A;
    let mut carrier = tracked(9, A::Owner, "acme", false);
    carrier.summary.head_branch = "develop".into();
    let observed = pull_request_candidates(
        &repository(),
        ROOT,
        &branches(&["main", "develop"]),
        &[],
        TrackedBranchPullRequestList {
            pull_requests: vec![tracked(1, A::Member, "acme", false), carrier],
            truncated: false,
        },
    );
    let numbers = observed
        .candidates
        .iter()
        .map(|candidate| candidate.external_id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(numbers, vec!["1"]);
}

// Durable behaviour through the source refresh.

fn import_pull_request(fixture: &mut Fixture, number: u64, task_id: &str) {
    use PullRequestAuthorAssociation as A;
    let mut pull_request = tracked(number, A::Member, "acme", false);
    pull_request.summary.base_branch = "develop".into();
    let observed = pull_request_candidates(
        &repository(),
        ROOT,
        &branches(&["main", "develop"]),
        &[],
        TrackedBranchPullRequestList {
            pull_requests: vec![pull_request],
            truncated: false,
        },
    );
    fixture.refresh("pr-source", observed, 20 + number);
    fixture.import("pr-source", &number.to_string(), task_id);
}

fn refresh_with(fixture: &mut Fixture, host: &FakeHost, open: Vec<u64>, now: u64) {
    use PullRequestAuthorAssociation as A;
    let source = fixture
        .runtime
        .store
        .task_source_configurations()
        .iter()
        .find(|source| source.id == "pr-source")
        .unwrap()
        .clone();
    let followed = fixture.runtime.followed_task_changes(&source);
    let open_numbers = open.iter().copied().collect::<HashSet<_>>();
    let landings = observe_landings(
        host,
        &repository(),
        &source.tracked_branches,
        &followed,
        &open_numbers,
        0,
        None,
    );
    let pull_requests = open
        .into_iter()
        .map(|number| {
            let mut pull_request = tracked(number, A::Member, "acme", false);
            pull_request.summary.base_branch = "develop".into();
            pull_request
        })
        .collect();
    let mut observed = pull_request_candidates(
        &repository(),
        ROOT,
        &source.tracked_branches,
        &[],
        TrackedBranchPullRequestList {
            pull_requests,
            truncated: false,
        },
    );
    observed.landings = Some(landings);
    fixture.refresh("pr-source", observed, now);
}

fn source_landings(fixture: &Fixture) -> Vec<TaskLanding> {
    fixture.runtime.store.task_landings().to_vec()
}

#[test]
fn refresh_records_landings_once_and_a_later_refresh_completes_a_failed_hop() {
    let mut fixture = Fixture::new(None);
    fixture.create_source("pr-source", "review");
    import_pull_request(&mut fixture, 1, "task-1");

    // The pull request merged into develop; the carrier into main cannot be
    // decided yet because the host is down for that question.
    let mut host = FakeHost {
        followed: vec![(
            1,
            FollowedPullRequestState::Merged(merged(1, "develop", "feature/1", 'x', 'a', 100)),
        )],
        merged: vec![merged(60, "main", "develop", 'h', 'm', 200)],
        ..Default::default()
    };
    refresh_with(&mut fixture, &host, vec![], 40);
    assert_eq!(
        source_landings(&fixture),
        vec![landing("task-1", "develop", 'a', 1, 100)]
    );
    assert!(
        fixture
            .runtime
            .store
            .pull_request_carrier_decisions()
            .is_empty()
    );

    // The same answers again change nothing: no revision churn.
    let revision = fixture.runtime.state_revision();
    refresh_with(&mut fixture, &host, vec![], 50);
    assert_eq!(fixture.runtime.state_revision(), revision);

    // The host answers now; the hop completes and is not asked again.
    host = host.contains('a', 'h', CommitComparison::Ahead);
    refresh_with(&mut fixture, &host, vec![], 60);
    assert_eq!(
        source_landings(&fixture),
        vec![
            landing("task-1", "develop", 'a', 1, 100),
            landing("task-1", "main", 'm', 60, 200),
        ]
    );
    let revision = fixture.runtime.state_revision();
    let asked = host.compare_calls.borrow().len();
    refresh_with(&mut fixture, &host, vec![], 70);
    assert_eq!(fixture.runtime.state_revision(), revision);
    assert_eq!(host.compare_calls.borrow().len(), asked);

    // The projection draws the path.
    let task = fixture
        .runtime
        .store
        .tasks()
        .iter()
        .find(|task| task.id == "task-1")
        .unwrap()
        .clone();
    let projected = fixture.runtime.task_projection(&task).unwrap();
    assert_eq!(projected["pull_request_landings"][0]["branch"], "develop");
    assert_eq!(projected["pull_request_landings"][1]["branch"], "main");
    assert_eq!(
        projected["pull_request_landings"][1]["short_oid"],
        oid('m')[..7]
    );
    assert_eq!(
        projected["pull_request_landings"][1]["pull_request_number"],
        60
    );
    assert!(projected.get("pull_request_closed_unmerged").is_none());

    // A restart keeps the landings.
    let state_path = fixture.root.join("state.json");
    let reopened = termloop_store::Store::open(&state_path).unwrap();
    assert_eq!(reopened.task_landings().len(), 2);
}

#[test]
fn a_pull_request_closed_without_merging_is_marked_and_cleared_when_reopened() {
    let mut fixture = Fixture::new(None);
    fixture.create_source("pr-source", "review");
    import_pull_request(&mut fixture, 2, "task-2");
    let host = FakeHost {
        followed: vec![(2, FollowedPullRequestState::ClosedUnmerged)],
        ..Default::default()
    };
    refresh_with(&mut fixture, &host, vec![], 40);
    let marked = |fixture: &Fixture| {
        fixture
            .runtime
            .store
            .issue_links()
            .iter()
            .find(|link| link.task_id == "task-2")
            .unwrap()
            .pull_request_closed_unmerged
    };
    assert!(marked(&fixture));
    assert!(source_landings(&fixture).is_empty());
    let task = fixture
        .runtime
        .store
        .tasks()
        .iter()
        .find(|task| task.id == "task-2")
        .unwrap()
        .clone();
    // The Task stays as it was: a person decides.
    assert_eq!(task.status, termloop_domain::TaskStatus::Open);
    assert_eq!(
        fixture.runtime.task_projection(&task).unwrap()["pull_request_closed_unmerged"],
        true
    );
    // Still closed: asked again, nothing changes.
    let revision = fixture.runtime.state_revision();
    refresh_with(&mut fixture, &host, vec![], 50);
    assert_eq!(fixture.runtime.state_revision(), revision);
    assert_eq!(*host.merge_calls.borrow(), vec![vec![2], vec![2]]);

    // Reopened: it is listed open again and the marker goes.
    refresh_with(&mut fixture, &FakeHost::default(), vec![2], 60);
    assert!(!marked(&fixture));
}

#[test]
fn a_failed_refresh_and_a_jira_source_touch_no_landing() {
    let mut fixture = Fixture::new(None);
    fixture.create_source("pr-source", "review");
    import_pull_request(&mut fixture, 1, "task-1");
    let generation = fixture
        .runtime
        .task_source_view_by_id("pr-source")
        .unwrap()
        .configuration
        .generation;
    let revision = fixture.runtime.state_revision();
    let plan = fixture
        .runtime
        .prepare_task_source_refresh("pr-source", generation, 90)
        .unwrap();
    fixture
        .runtime
        .apply_task_source_refresh(
            plan,
            TaskSourceRefreshOutcome::Failure {
                reason: TaskSourceFailure::ProviderUnavailable,
                retry_after_seconds: None,
            },
            90,
        )
        .unwrap();
    assert_eq!(fixture.runtime.state_revision(), revision);
    assert!(source_landings(&fixture).is_empty());
    // An observation without landings asks for nothing.
    fixture.refresh(
        "pr-source",
        TaskSourceObservation {
            candidates: vec![],
            truncated: false,
            landings: None,
            watched: None,
            changes: None,
            releases: None,
            opened: Vec::new(),
            opened_failure: None,
        },
        95,
    );
    assert!(source_landings(&fixture).is_empty());
}

#[test]
fn the_followed_window_keeps_places_for_marked_pull_requests_and_rotates() {
    let host = FakeHost::default();
    let mut tasks = (1..=25)
        .map(|number| followed(&format!("task-{number}"), number, vec![]))
        .collect::<Vec<_>>();
    tasks.extend((101..=106).map(|number| {
        let mut task = followed(&format!("task-{number}"), number, vec![]);
        task.closed_unmerged = true;
        task
    }));
    let mut asked_marked = HashSet::new();
    for rotation in 0..6 {
        observe_landings(
            &host,
            &repository(),
            &branches(&["development"]),
            &tasks,
            &HashSet::new(),
            rotation,
            None,
        );
        let numbers = host.merge_calls.borrow().last().unwrap().clone();
        assert_eq!(numbers.len(), MAX_FOLLOWED_PULL_REQUESTS);
        let marked = numbers.iter().filter(|number| **number > 100).count();
        assert_eq!(marked, MARKED_FOLLOWED_SLOTS_MIN);
        asked_marked.extend(numbers.into_iter().filter(|number| *number > 100));
    }
    // No marked pull request is starved.
    assert_eq!(asked_marked.len(), 6);

    // With few unmarked ones waiting, marked ones fill the rest.
    observe_landings(
        &host,
        &repository(),
        &branches(&["development"]),
        &tasks[20..],
        &HashSet::new(),
        0,
        None,
    );
    assert_eq!(host.merge_calls.borrow().last().unwrap().len(), 11);
}

fn marked_link(fixture: &Fixture, task_id: &str) -> bool {
    fixture
        .runtime
        .store
        .issue_links()
        .iter()
        .find(|link| link.task_id == task_id)
        .unwrap()
        .pull_request_closed_unmerged
}

#[test]
fn a_pull_request_reopened_and_merged_between_refreshes_lands_and_loses_its_marker() {
    let mut fixture = Fixture::new(None);
    fixture.create_source("pr-source", "review");
    import_pull_request(&mut fixture, 3, "task-3");
    let closed = FakeHost {
        followed: vec![(3, FollowedPullRequestState::ClosedUnmerged)],
        ..Default::default()
    };
    refresh_with(&mut fixture, &closed, vec![], 40);
    assert!(marked_link(&fixture, "task-3"));

    // Never seen open again: reopened and merged before the next refresh.
    let merged_host = FakeHost {
        followed: vec![(
            3,
            FollowedPullRequestState::Merged(merged(3, "develop", "feature/3", 'x', 'c', 300)),
        )],
        ..Default::default()
    };
    let revision = fixture.runtime.state_revision();
    refresh_with(&mut fixture, &merged_host, vec![], 50);
    assert_eq!(*merged_host.merge_calls.borrow(), vec![vec![3]]);
    assert_eq!(
        source_landings(&fixture),
        vec![landing("task-3", "develop", 'c', 3, 300)]
    );
    assert!(!marked_link(&fixture, "task-3"));
    // One store update did both; the merged head, unknown until now, is
    // the one write before it.
    assert_eq!(fixture.runtime.state_revision(), revision + 2);

    // A landed Task is never marked again, whatever is reported.
    refresh_with(&mut fixture, &closed, vec![], 60);
    assert!(!marked_link(&fixture, "task-3"));
}

#[test]
fn a_marked_pull_request_seen_open_by_number_loses_its_marker() {
    let mut fixture = Fixture::new(None);
    fixture.create_source("pr-source", "review");
    import_pull_request(&mut fixture, 4, "task-4");
    let closed = FakeHost {
        followed: vec![(4, FollowedPullRequestState::ClosedUnmerged)],
        ..Default::default()
    };
    refresh_with(&mut fixture, &closed, vec![], 40);
    assert!(marked_link(&fixture, "task-4"));

    // Unknown changes nothing.
    let unknown = FakeHost {
        followed: vec![(4, FollowedPullRequestState::Unknown)],
        ..Default::default()
    };
    refresh_with(&mut fixture, &unknown, vec![], 45);
    assert!(marked_link(&fixture, "task-4"));

    // Open again but outside the open listing (retargeted, or beyond its
    // window): the by-number answer clears the marker.
    let reopened = FakeHost {
        followed: vec![(4, FollowedPullRequestState::Open)],
        ..Default::default()
    };
    refresh_with(&mut fixture, &reopened, vec![], 50);
    assert!(!marked_link(&fixture, "task-4"));
    assert!(source_landings(&fixture).is_empty());
}

/// `external_id` is a candidate this very refresh observed.
fn observed_open(fixture: &Fixture, external_id: &str, sequence: u64) -> bool {
    fixture.runtime.task_source_runtime.entries["pr-source"]
        .candidates
        .iter()
        .any(|observation| {
            observation.candidate.external_id == external_id
                && observation.matches_scope
                && observation.observation_sequence == sequence
        })
}

#[test]
fn a_landing_failure_is_visible_keeps_what_was_learned_and_clears_on_a_clean_pass() {
    let mut fixture = Fixture::new(None);
    fixture.create_source("pr-source", "review");
    import_pull_request(&mut fixture, 1, "task-1");
    import_pull_request(&mut fixture, 2, "task-2");
    // Task 1 merged; the carrier question about it fails.
    let mut host = FakeHost {
        followed: vec![(
            1,
            FollowedPullRequestState::Merged(merged(1, "develop", "feature/1", 'x', 'a', 100)),
        )],
        merged: vec![merged(60, "main", "develop", 'h', 'm', 200)],
        ..Default::default()
    };
    refresh_with(&mut fixture, &host, vec![2], 40);
    let view = fixture.runtime.task_source_view_by_id("pr-source").unwrap();
    assert_eq!(view.status, crate::TaskSourceRuntimeStatus::Attention);
    assert_eq!(view.failure, Some(TaskSourceFailure::ProviderUnavailable));
    // The open pull request is still a candidate and the listing counts as
    // a success; it does not hold back the next refresh.
    assert!(observed_open(&fixture, "2", view.observation_sequence));
    assert_eq!(view.last_successful_at_epoch_ms, Some(40));
    assert_eq!(view.retry_after_epoch_ms, None);
    // The own landing learned in the same pass is kept.
    assert_eq!(
        source_landings(&fixture),
        vec![landing("task-1", "develop", 'a', 1, 100)]
    );

    host = host.contains('a', 'h', CommitComparison::Ahead);
    refresh_with(&mut fixture, &host, vec![2], 50);
    let view = fixture.runtime.task_source_view_by_id("pr-source").unwrap();
    assert_eq!(view.failure, None);
    assert_eq!(view.status, crate::TaskSourceRuntimeStatus::Idle);
    assert_eq!(source_landings(&fixture).len(), 2);

    // A failed listing of merges is visible too, and also clears.
    let down = FakeHost {
        merges_failure: Some(ProviderFailure::RateLimited),
        ..Default::default()
    };
    refresh_with(&mut fixture, &down, vec![2], 60);
    let view = fixture.runtime.task_source_view_by_id("pr-source").unwrap();
    assert_eq!(view.failure, Some(TaskSourceFailure::RateLimited));
    assert!(observed_open(&fixture, "2", view.observation_sequence));
    refresh_with(&mut fixture, &host, vec![2], 70);
    assert_eq!(
        fixture
            .runtime
            .task_source_view_by_id("pr-source")
            .unwrap()
            .failure,
        None
    );
}

#[test]
fn a_pull_request_of_a_workflow_is_followed_until_it_merged() {
    use PlaybookActionPullRequestState::{ClosedUnmerged, Merged, Open};
    let opened = |number, state| PlaybookActionPullRequest {
        repository: "acme/widgets".into(),
        number,
        base_branch: "development".into(),
        state,
        shared: false,
        merge_commit: None,
        merged_at_epoch_ms: None,
    };
    let host = FakeHost {
        followed: vec![
            (
                9,
                FollowedPullRequestState::Merged(merged(9, "development", "fix", 'a', 'm', 50)),
            ),
            (10, FollowedPullRequestState::ClosedUnmerged),
            (11, FollowedPullRequestState::Unknown),
        ],
        ..FakeHost::default()
    };
    let known = [
        opened(9, Open),
        opened(10, Open),
        opened(11, Open),
        opened(12, Open),
        opened(13, ClosedUnmerged),
        opened(14, ClosedUnmerged),
        PlaybookActionPullRequest {
            repository: "acme/elsewhere".into(),
            ..opened(15, Open)
        },
    ];
    let see = |host: &FakeHost, known: &[PlaybookActionPullRequest]| {
        observe_opened(
            host,
            &repository(),
            &branches(&["development"]),
            known,
            &HashSet::from([12, 13]),
            0,
        )
    };
    let seen = see(&host, &known).unwrap();
    assert_eq!(
        seen.iter()
            .map(|seen| (seen.number, seen.state))
            .collect::<Vec<_>>(),
        [(13, Open), (9, Merged), (10, ClosedUnmerged)]
    );
    assert_eq!(seen[1].merge_commit, Some(oid('m')));
    assert_eq!(*host.merge_calls.borrow(), [vec![9, 10, 11]]);
    // With nothing to ask, nothing is asked.
    assert!(see(&host, &known[3..4]).unwrap().is_empty());
    assert_eq!(host.merge_calls.borrow().len(), 1);
    let failing = FakeHost {
        merges_failure: Some(ProviderFailure::ProviderUnavailable),
        ..FakeHost::default()
    };
    assert!(see(&failing, &known).is_err());
}

#[test]
fn whose_change_it_is_is_still_asked_after_it_landed() {
    let landed = |number| {
        let task = format!("task-{number}");
        let own = landing(&task, "main", 'm', number, 1);
        followed(&task, number, vec![own])
    };
    let mut unknown = landed(1);
    unknown.needs_developer = true;
    assert_eq!(
        followed_window(&[&unknown, &landed(2)], &HashSet::new(), 0),
        [1]
    );
    let mut merge = merged(1, "main", "feature/1", 'a', 'm', 1);
    merge.opened_by = Some(PullRequestOpener {
        login: "octo-cat".into(),
        bot: false,
        opened_at_epoch_ms: None,
    });
    let host = FakeHost {
        followed: vec![(1, FollowedPullRequestState::Merged(merge.clone()))],
        ..Default::default()
    };
    let observed = observe_landings(
        &host,
        &repository(),
        &branches(&["main"]),
        &[unknown],
        &HashSet::new(),
        0,
        None,
    );
    assert_eq!(
        observed.opened_by,
        [("task-1".to_owned(), merge.opened_by.unwrap())]
    );
}
