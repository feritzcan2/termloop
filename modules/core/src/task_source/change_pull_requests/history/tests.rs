//! Counting, on real temporary Git repositories; the pull requests are a
//! fake GitHub's.

use super::super::tests::{Hosted, repository};
use super::*;
use termloop_domain::{ChangeHistoryClass as Class, ChangeHistoryHop, ProjectChangeHistory};

struct Fake<'a> {
    hosted: &'a Hosted,
    /// The list ends here, as if there were more.
    listed_since: u64,
    failure: Option<ProviderFailure>,
}

impl HistoryHost for Fake<'_> {
    fn merged(
        &self,
        _repository: &GitHubRepository,
        base_branch: &str,
        since_epoch_ms: u64,
    ) -> Result<MergedPullRequestList, ProviderFailure> {
        let read_since = since_epoch_ms.max(self.listed_since);
        let mut merged = self.hosted.merged_into(base_branch);
        for one in &mut merged {
            let committed = self
                .hosted
                .git(&["show", "-s", "--format=%ct", &one.merge_commit_oid]);
            // The numbers of a test are in the order they merge.
            one.merged_at_epoch_ms = committed.parse::<u64>().unwrap() * 1_000 + one.number;
        }
        merged.retain(|one| one.merged_at_epoch_ms >= read_since);
        merged.sort_by_key(|one| std::cmp::Reverse(one.merged_at_epoch_ms));
        Ok(MergedPullRequestList {
            merged,
            truncated: self.listed_since > since_epoch_ms,
            read_since_epoch_ms: read_since,
        })
    }

    fn facts(
        &self,
        _repository: &GitHubRepository,
        numbers: &[u64],
    ) -> Result<Vec<Option<ChangePullRequestFacts>>, ProviderFailure> {
        match self.failure {
            Some(failure) => Err(failure),
            None => Ok(numbers
                .iter()
                .map(|number| self.hosted.describe(*number))
                .collect()),
        }
    }
}

fn soon() -> u64 {
    termloop_platform::current_epoch_ms() + 1_000
}

fn count_as(fake: &Fake<'_>, names: &[(&str, bool)], now: u64) -> Result<ChangeHistory, Failure> {
    let hosted = fake.hosted;
    let branches = names
        .iter()
        .map(|(name, tracked)| Branch {
            name: (*name).into(),
            tracked: *tracked,
            tip: ObjectId::from_hex(hosted.oid(name).into_bytes()).unwrap(),
        })
        .collect();
    let history = Counting {
        host: fake,
        repository: &repository(),
        runner: &hosted.runner,
        folder: &hosted.root,
        now,
    }
    .count(branches, names.len())?;
    let record = ProjectChangeHistory {
        project_id: "project".into(),
        history: Some(history.clone()),
        watch: None,
    };
    assert!(record.is_valid(), "{history:?}");
    Ok(history)
}

fn fake(hosted: &Hosted) -> Fake<'_> {
    Fake {
        hosted,
        listed_since: 0,
        failure: None,
    }
}

fn count_at(hosted: &Hosted, now: u64) -> ChangeHistory {
    count_as(
        &fake(hosted),
        &[("development", true), ("master", true)],
        now,
    )
    .unwrap()
}

fn hop(hosted: &Hosted) -> ChangeHistoryHop {
    let history = count_at(hosted, soon());
    assert!(!history.truncated);
    let [hop] = &history.hops[..] else {
        panic!("one hop: {history:?}");
    };
    hop.clone()
}

/// Released, same commits, same code, picked, same ticket, pushed, not found.
fn classes(hop: &ChangeHistoryHop) -> [u64; 7] {
    [
        hop.released,
        hop.same_commits,
        hop.same_code,
        hop.picked,
        hop.same_ticket,
        hop.direct_pushes,
        hop.not_found,
    ]
}

/// A change of one line, merged into `development`.
fn change(hosted: &Hosted, number: u64, line: usize, how: &str) -> String {
    let ticket = format!("pay-{number}");
    hosted.open(
        number,
        "development",
        &ticket,
        &format!("Change {number}"),
        |it| {
            let file = format!("{ticket}.txt");
            std::fs::write(it.root.join(file), format!("{line}\n")).unwrap();
            it.git(&["add", "."]);
            it.git(&["commit", "-m", &format!("Change {number}")]);
        },
    );
    hosted.merge(number, how)
}

fn release(hosted: &Hosted, number: u64, how: &str) {
    // The head of the pull request is `development` as it is now.
    hosted.release(number, "development", "master");
    hosted.merge(number, how);
}

#[test]
fn a_release_carries_changes_however_they_and_it_were_merged() {
    for how in ["merge", "squash", "rebase"] {
        let hosted = Hosted::new();
        for (number, own) in [(1, "merge"), (2, "squash"), (3, "rebase")] {
            change(&hosted, number, 1, own);
        }
        release(&hosted, 10, "merge");
        let found = hop(&hosted);
        assert_eq!(classes(&found), [3, 0, 0, 0, 0, 0, 0], "{how}");
        assert_eq!(found.release_pull_requests, 1);
        assert_eq!(found.second_pull_requests, 0);
        assert!(found.median_delay_ms.is_some());
        assert_eq!(found.examples[0].later_number, Some(10));

        change(&hosted, 11, 2, "squash");
        release(&hosted, 12, how);
        let found = hop(&hosted);
        assert_eq!(classes(&found), [4, 0, 0, 0, 0, 0, 0], "{how}");
        assert_eq!(found.release_pull_requests, 2);
    }
}

#[test]
fn a_clean_pick_is_the_same_code_with_and_without_a_trailer() {
    for (own, second) in [
        ("merge", "merge"),
        ("squash", "squash"),
        ("rebase", "rebase"),
        ("squash", "merge"),
    ] {
        let hosted = Hosted::new();
        change(&hosted, 1, 1, own);
        change(&hosted, 2, 2, own);
        for (number, first, trailer) in [(3, "pay-1", true), (4, "pay-2", false)] {
            let picked = format!("{first}-master");
            hosted.open(number, "master", &picked, "Take it on", |it| {
                it.pick(&[first], trailer);
            });
            hosted.merge(number, second);
        }
        let found = hop(&hosted);
        assert_eq!(classes(&found), [0, 0, 2, 0, 0, 0, 0], "{own} {second}");
        assert_eq!(found.second_pull_requests, 2);
        assert_eq!(found.release_pull_requests, 0);
        let example = &found.examples[0];
        assert_eq!(
            (example.earlier_number, example.later_number),
            (Some(2), Some(4))
        );
    }
}

#[test]
fn a_pick_that_was_changed_keeps_only_what_still_connects_it() {
    for (trailer, expected) in [
        (true, [0, 0, 0, 1, 0, 0, 0]),
        (false, [0, 0, 0, 0, 1, 0, 0]),
    ] {
        let hosted = Hosted::new();
        // `master` has another line there, so the pick conflicts.
        hosted.open(1, "master", "hotfix", "Urgent", |it| {
            it.commit("pay.txt", &[(5, "urgent")], "Urgent");
        });
        hosted.merge(1, "merge");
        hosted.open(2, "development", "pay-79", "Round the total", |it| {
            it.commit("pay.txt", &[(5, "rounded")], "Round the total");
        });
        hosted.merge(2, "merge");
        hosted.open(3, "master", "pay-79-master", "Round the total", |it| {
            it.pick_resolving("pay-79", trailer, &[(5, "urgent rounded")]);
        });
        hosted.merge(3, "merge");
        let mut found = hop(&hosted);
        // The urgent one never was on `development`.
        found.not_found -= 1;
        assert_eq!(classes(&found), expected);
        assert_eq!(found.second_pull_requests, 1);
    }
}

#[test]
fn a_change_written_again_for_the_same_ticket_is_only_that() {
    let hosted = Hosted::new();
    change(&hosted, 79, 1, "squash");
    hosted.open(80, "master", "again", "PAY-79 once more", |it| {
        it.commit("tax.txt", &[(3, "other")], "Other code");
    });
    hosted.merge(80, "squash");
    hosted.open(81, "master", "unknown", "Something else", |it| {
        it.commit("tax.txt", &[(3, "other"), (9, "more")], "More code");
    });
    hosted.merge(81, "squash");
    let found = hop(&hosted);
    assert_eq!(classes(&found), [0, 0, 0, 0, 1, 0, 1]);
    assert_eq!(found.second_pull_requests, 1);
}

#[test]
fn one_branch_merged_into_both_has_the_same_commits() {
    let hosted = Hosted::new();
    change(&hosted, 1, 1, "merge");
    hosted.reopen(2, 1, "master");
    hosted.merge(2, "merge");
    let found = hop(&hosted);
    assert_eq!(classes(&found), [0, 1, 0, 0, 0, 0, 0]);
    assert_eq!(found.second_pull_requests, 1);
}

#[test]
fn a_push_is_counted_and_may_still_be_an_earlier_change() {
    let hosted = Hosted::new();
    change(&hosted, 1, 1, "squash");
    change(&hosted, 2, 2, "squash");
    hosted.git(&["checkout", "master"]);
    hosted.commit("tax.txt", &[(1, "by hand")], "By hand");
    hosted.pick(&["development"], false);
    let found = hop(&hosted);
    assert_eq!(classes(&found), [0, 0, 0, 0, 0, 2, 0]);
    assert_eq!(found.second_pull_requests, 0);
    let later = count_at(&hosted, soon() + 10 * DAY_MS).hops.remove(0);
    assert_eq!(later.not_on_later, 1);
    assert_eq!(later.not_on_later_examples, [1]);
}

#[test]
fn a_mixed_repository_shows_each_way() {
    let hosted = Hosted::new();
    change(&hosted, 1, 1, "squash");
    // Taken on ahead of the release that has it too.
    hosted.open(2, "master", "pay-1-master", "Now", |it| {
        it.pick(&["development"], true);
    });
    hosted.merge(2, "squash");
    change(&hosted, 3, 3, "merge");
    change(&hosted, 4, 4, "squash");
    hosted.release(5, "development", "master");
    // The picked file is there already, exactly the same.
    hosted.merge(5, "merge");
    change(&hosted, 6, 6, "squash");
    let found = hop(&hosted);
    assert_eq!(classes(&found), [2, 0, 1, 0, 0, 0, 0]);
    assert_eq!(found.release_pull_requests, 1);
    assert_eq!(found.not_on_later, 0, "it is not expected there yet");
    let classes_shown = found
        .examples
        .iter()
        .map(|example| example.class)
        .collect::<Vec<_>>();
    assert_eq!(
        classes_shown,
        [Class::Released, Class::Released, Class::SameCode]
    );
}

#[test]
fn nothing_happened_is_zero_and_no_failure() {
    let hosted = Hosted::new();
    let found = hop(&hosted);
    assert_eq!(found.changes, 0);
    assert_eq!(found.median_delay_ms, None);
    change(&hosted, 1, 1, "merge");
    let much_later = count_at(&hosted, soon() + 200 * DAY_MS);
    assert_eq!(much_later.hops[0].changes, 0);
    assert_eq!(much_later.hops[0].not_on_later, 0);
}

#[test]
fn what_could_not_be_read_is_said_and_never_counted() {
    let hosted = Hosted::new();
    change(&hosted, 1, 1, "merge");
    hosted.open(2, "master", "pay-1-master", "On", |it| {
        it.pick(&["pay-1"], true);
    });
    hosted.merge(2, "merge");
    let now = soon() + 30 * DAY_MS;
    let branches = [("development", true), ("master", true)];
    let short = Fake {
        listed_since: now - 6 * DAY_MS,
        ..fake(&hosted)
    };
    let history = count_as(&short, &branches, now).unwrap();
    assert!(history.truncated);
    assert_eq!(history.since_epoch_ms, now - 4 * DAY_MS);
    assert_eq!(history.hops[0].changes, 0);

    let refused = Fake {
        failure: Some(ProviderFailure::RateLimited),
        ..fake(&hosted)
    };
    assert_eq!(
        count_as(&refused, &branches, now),
        Err(Failure::RateLimited)
    );
}

#[test]
fn a_single_followed_branch_is_seen_beside_the_usual_ones() {
    let names = |tracked: &str| {
        wanted_branches(&[tracked.to_owned()])
            .into_iter()
            .map(|(name, tracked)| format!("{name}{}", if tracked { "*" } else { "" }))
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert_eq!(
        names("master"),
        "development develop dev staging stage test master* production prod"
    );
    assert_eq!(
        names("trunk"),
        "development develop dev trunk* main master production prod"
    );
    let two = wanted_branches(&["a".into(), "b".into()]);
    assert_eq!(two, [("a".to_owned(), true), ("b".to_owned(), true)]);

    let hosted = Hosted::new();
    change(&hosted, 1, 1, "merge");
    release(&hosted, 2, "merge");
    let history = count_as(
        &fake(&hosted),
        &[("development", false), ("master", true)],
        soon(),
    )
    .unwrap();
    assert!(!history.branches[0].tracked && history.branches[1].tracked);
    assert_eq!(history.hops[0].released, 1);
}

/// The clone's remote names a GitHub repository; Git is told to find that one
/// in the same folder instead.
#[test]
fn the_branches_are_fetched_into_refs_of_their_own() {
    let hosted = Hosted::new();
    change(&hosted, 1, 1, "merge");
    let url = "https://github.com/acme/widgets.git";
    hosted.git(&["remote", "set-url", "origin", url]);
    let instead = format!("url.{}.insteadOf", hosted.root.display());
    hosted.git(&["config", &instead, url]);
    let refs = hosted.git(&["for-each-ref", "--format=%(refname)"]);
    let count = |tracked: &[&str]| ChangeHistoryCount {
        project_id: "project".into(),
        project_folder: hosted.root.clone(),
        tracked_branches: tracked.iter().map(|name| (*name).into()).collect(),
        github: None,
    };
    let fetch =
        |tracked: &[&str]| count(tracked).fetch_branches(&hosted.runner, None, &repository());
    let found = fetch(&["master"])
        .unwrap()
        .into_iter()
        .map(|branch| (branch.name, branch.tracked))
        .collect::<Vec<_>>();
    assert_eq!(
        found,
        [("development", false), ("master", true)].map(|(name, tracked)| (name.into(), tracked))
    );
    let now = hosted.git(&["for-each-ref", "--format=%(refname)"]);
    let added = now
        .lines()
        .filter(|name| !refs.lines().any(|known| known == *name))
        .collect::<Vec<_>>();
    assert!(!added.is_empty());
    assert!(
        added
            .iter()
            .all(|name| name.starts_with("refs/termloop/history/project/")),
        "{added:?}"
    );
    assert!(matches!(
        fetch(&["development", "gone"]),
        Err(Failure::BranchMissing)
    ));
    assert_eq!(count(&[]).count(), Err(Failure::NoBranches));
}
