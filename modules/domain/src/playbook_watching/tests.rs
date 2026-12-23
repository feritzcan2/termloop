use super::*;
use crate::playbook_exits::tests as exits;
use crate::{
    PlaybookNoExit, PlaybookStopReason, PlaybookYesExit, playbook_exit_problem, playbook_has_exits,
    playbook_task_position,
};

const NOW: u64 = 1_000;

fn step(id: &str, keep_watching: bool) -> PlaybookMilestone {
    PlaybookMilestone {
        keep_watching,
        ..exits::step(id, PlaybookYesExit::Next, PlaybookNoExit::Stay)
    }
}

fn yes(id: &str, at: u64) -> PlaybookStepProgress {
    PlaybookStepProgress {
        decided_at_epoch_ms: at,
        ..exits::answer(&[step(id, false)], 0, PlaybookStepVerdict::Passed)
    }
}

/// opened, healthy (watched), tested (watched), merged.
fn steward() -> Vec<PlaybookMilestone> {
    vec![
        step("opened", false),
        step("healthy", true),
        step("tested", true),
        step("merged", false),
    ]
}

fn fact(kind: PlaybookWatchReasonKind, at_epoch_ms: u64) -> PlaybookWatchFact {
    PlaybookWatchFact::feedback(
        PlaybookWatchReason::new(kind, None),
        &format!("{kind:?}{at_epoch_ms}"),
        at_epoch_ms,
    )
}

fn comment(id: &str, at_epoch_ms: u64) -> PlaybookWatchFact {
    PlaybookWatchFact::feedback(
        PlaybookWatchReason::new(PlaybookWatchReasonKind::ReviewComment, None),
        id,
        at_epoch_ms,
    )
}

/// What run `run` of "healthy" was given, and its yes at `yes_at`.
fn read(run: &str, seen: Option<&[PlaybookWatchFact]>, yes_at: Option<u64>) -> PlaybookWatchedRead {
    PlaybookWatchedRead {
        milestone_id: "healthy".into(),
        run_id: run.into(),
        read_at_epoch_ms: 5,
        seen: seen.map(PlaybookSeenFacts::of),
        yes_at_epoch_ms: yes_at,
    }
}

#[test]
fn a_watched_step_is_an_exit() {
    let steps = steward();
    assert!(playbook_has_exits(&steps));
    assert_eq!(playbook_exit_problem(&steps), None);
    assert!(!playbook_has_exits(&[step("opened", false)]));
}

#[test]
fn only_a_task_at_or_past_a_watched_step_is_watched() {
    let steps = steward();
    for (passed, watched) in [(0, false), (1, true), (2, true), (3, true)] {
        let route = PlaybookTaskRoute::in_order("task", &steps, passed);
        assert_eq!(
            route.is_watched(&steps, PlaybookPosition::At(passed)),
            watched
        );
    }
    let route = PlaybookTaskRoute::in_order("task", &steps, 4);
    assert!(!route.is_watched(&steps, PlaybookPosition::Done));
    assert!(!route.is_watched(&steps, PlaybookPosition::Stopped));
}

#[test]
fn a_fact_returns_to_the_earliest_yes_it_came_after() {
    let steps = steward();
    let route = PlaybookTaskRoute::in_order("task", &steps, 3);
    let answers = [yes("opened", 5), yes("healthy", 10), yes("tested", 20)];
    let back = |facts: &[PlaybookWatchFact], handled: &[PlaybookWatchFact]| {
        let watch = PlaybookPullRequestWatch {
            handled: PlaybookSeenFacts::of(handled),
            ..PlaybookPullRequestWatch::default()
        };
        route
            .watch_return(&steps, &answers, 3, facts, &watch)
            .map(|back| (back.target, back.reasons.len()))
    };
    use PlaybookWatchReasonKind::{CiFailed, MergeConflict};
    // Nothing was read for these yeses, so their time decides.
    assert_eq!(back(&[fact(CiFailed, 10)], &[]), None);
    assert_eq!(back(&[fact(CiFailed, 15)], &[]), Some((1, 1)));
    // What the Task was already taken back for is not new again.
    assert_eq!(back(&[fact(CiFailed, 15)], &[fact(CiFailed, 15)]), None);
    assert_eq!(
        back(
            &[
                fact(CiFailed, 30),
                fact(MergeConflict, 25),
                fact(CiFailed, 9)
            ],
            &[fact(CiFailed, 15)]
        ),
        Some((1, 2))
    );
}

#[test]
fn a_yes_settles_what_its_own_run_was_given_whatever_the_clocks_say() {
    let steps = steward();
    let route = PlaybookTaskRoute::in_order("task", &steps, 3);
    let answers = [yes("healthy", 100), yes("tested", 1_000)];
    let returns = |read: PlaybookWatchedRead, fact: PlaybookWatchFact| {
        let mut watch = PlaybookPullRequestWatch::default();
        watch.note_read(read);
        assert!(watch.is_valid());
        route
            .watch_return(&steps, &answers, 3, &[fact], &watch)
            .is_some()
    };
    let given = [comment("given", 400)];
    let run = |yes_at| read("run", Some(&given), yes_at);
    // Given to the run, though GitHub's clock is ahead of this one.
    assert!(!returns(run(Some(100)), comment("given", 400)));
    // Not given to it, though it came long before the yes.
    assert!(returns(run(Some(100)), comment("meanwhile", 50)));
    assert!(returns(run(Some(100)), comment("after", 200)));
    // A run that never answered, or another yes: only the time decides.
    for other in [None, Some(90)] {
        assert!(!returns(run(other), comment("meanwhile", 50)));
        assert!(returns(run(other), comment("given", 400)));
    }
    // GitHub did not answer: what came after it was asked is not known.
    let unread = || read("run", None, Some(100));
    assert!(!returns(unread(), comment("earlier", 5)));
    assert!(returns(unread(), comment("meanwhile", 50)));
    // A conflict of unknown beginning settles only where it was read or a
    // person looked.
    let conflict = || {
        PlaybookWatchedConflict::NeverSeen
            .seen(true, 7)
            .fact()
            .unwrap()
    };
    assert!(returns(run(Some(100)), conflict()));
    assert!(returns(unread(), conflict()));
    assert!(!returns(run(None), conflict()));
    assert!(!returns(
        read("run", Some(&[conflict()]), Some(100)),
        conflict()
    ));
}

#[test]
fn only_the_run_that_was_given_a_read_ties_its_yes_to_it() {
    let mut watch = PlaybookPullRequestWatch::default();
    watch.note_read(read("died", Some(&[]), None));
    watch.note_yes("healthy", "other", 7);
    watch.note_yes("tested", "died", 7);
    assert_eq!(watch.reads[0].yes_at_epoch_ms, None);
    watch.note_read(read("next", Some(&[]), None));
    watch.note_yes("healthy", "died", 7);
    assert_eq!(watch.reads.len(), 1);
    assert_eq!(watch.reads[0].yes_at_epoch_ms, None);
    watch.note_yes("healthy", "next", 7);
    assert_eq!(watch.reads[0].yes_at_epoch_ms, Some(7));
    for removed in 0..=crate::PLAYBOOK_MILESTONES_MAX {
        watch.note_read(PlaybookWatchedRead {
            milestone_id: format!("removed-{removed}"),
            ..read("run", None, None)
        });
    }
    assert!(watch.is_valid());
}

#[test]
fn more_facts_than_are_kept_by_name_are_settled_up_to_the_oldest_kept() {
    let mut facts = (1..=SEEN_FACTS_MAX as u64 + 50)
        .map(|at| comment(&format!("c{at}"), at))
        .collect::<Vec<_>>();
    facts.push(
        PlaybookWatchedConflict::Conflicting {
            since_epoch_ms: None,
        }
        .fact()
        .unwrap(),
    );
    let seen = PlaybookSeenFacts::of(&facts);
    assert!(seen.is_valid());
    assert!(facts.iter().all(|fact| seen.contains(fact)));
    assert!(!seen.contains(&comment("new", 100)));
    let long = PlaybookWatchFact::failed_check(&"é".repeat(400), 9);
    assert!(PlaybookSeenFacts::of(&[long]).is_valid());
}

#[test]
fn a_return_reopens_the_watched_step_and_the_entry_limit_ends_the_loop() {
    let steps = steward();
    let answers = [yes("opened", 5), yes("healthy", 10), yes("tested", 20)];
    let mut route = PlaybookTaskRoute::in_order("task", &steps, 3);
    for count in 1..=2 {
        let back = route
            .watch_return(
                &steps,
                &answers,
                3,
                &[fact(PlaybookWatchReasonKind::ReviewComment, 50)],
                &PlaybookPullRequestWatch::default(),
            )
            .unwrap();
        let moved = route.return_to_watched(&steps, 3, &back, 2, NOW);
        assert!(moved.route.is_valid() && moved.taken.is_valid());
        assert_eq!(moved.taken.milestone_id, "merged");
        assert_eq!(moved.taken.to_milestone_id.as_deref(), Some("healthy"));
        assert_eq!(moved.taken.watch_reasons, back.reasons);
        assert_eq!(moved.retired, ["healthy", "tested", "merged"]);
        assert_eq!(moved.route.entries_of("healthy"), count);
        let kept = [&answers[0]];
        assert_eq!(
            playbook_task_position(&steps, &kept, Some(&moved.route)),
            PlaybookPosition::At(1)
        );
        // It walks forward again.
        route = moved.route;
        for from in [1, 2] {
            route = route
                .leave(&steps, from, PlaybookStepAnswer::Yes, "ok", 10, NOW)
                .unwrap()
                .route;
        }
    }
    let back = PlaybookWatchReturn {
        target: 1,
        reasons: vec![PlaybookWatchReason::new(
            PlaybookWatchReasonKind::CiFailed,
            Some("build"),
        )],
    };
    let moved = route.return_to_watched(&steps, 3, &back, 2, NOW);
    assert!(moved.route.is_valid() && moved.route.is_stopped());
    assert_eq!(
        moved.taken.stop_reason,
        Some(PlaybookStopReason::StepEntryLimitReached)
    );
    assert_eq!(
        moved.route.stopped_on.as_deref(),
        Some("CI check “build” failed.")
    );
}

#[test]
fn a_conflict_counts_from_when_it_was_first_missing() {
    use PlaybookWatchedConflict as Conflict;
    let there = Conflict::NeverSeen.seen(true, 5);
    assert_eq!(
        there,
        Conflict::Conflicting {
            since_epoch_ms: None
        }
    );
    assert_eq!(there.seen(true, 6), there);
    let began = there.seen(false, 7).seen(true, 8);
    assert_eq!(
        began,
        Conflict::Conflicting {
            since_epoch_ms: Some(8)
        }
    );
    assert_eq!(began.seen(true, 9), began);
}

#[test]
fn a_reason_is_one_bounded_line_and_each_kind_appears_once() {
    let kind = PlaybookWatchReasonKind::ReviewComment;
    let reason = PlaybookWatchReason::new(kind, Some(&format!("a\n\u{202e}{}", "é".repeat(200))));
    assert!(watch_reasons_are_valid(std::slice::from_ref(&reason)));
    assert_eq!(PlaybookWatchReason::new(kind, Some(" \n")).detail, None);
    assert!(!watch_reasons_are_valid(&[reason.clone(), reason.clone()]));
    let longest = [
        PlaybookWatchReasonKind::CiFailed,
        PlaybookWatchReasonKind::MergeConflict,
        PlaybookWatchReasonKind::ChangesRequested,
        kind,
    ]
    .map(|kind| PlaybookWatchReason::new(kind, reason.detail.as_deref()));
    assert!(watch_reasons_text(&longest).len() < crate::PLAYBOOK_EVIDENCE_MAX_BYTES);
}

#[test]
fn a_person_cannot_be_watched_for() {
    let mut human = step("approved", true);
    assert!(human.is_valid());
    human.gate = crate::PlaybookGateKind::Human;
    human.approver = Some("Release manager".into());
    assert!(!human.is_valid());
    human.keep_watching = false;
    assert!(human.is_valid());
    assert_eq!(human.on_yes, PlaybookYesExit::Next);
    assert_eq!(human.on_no, PlaybookNoExit::Stay);
}
