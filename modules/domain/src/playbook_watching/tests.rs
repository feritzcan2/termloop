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
    PlaybookWatchFact {
        reason: PlaybookWatchReason::new(kind, None),
        at_epoch_ms,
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
    let back = |facts: &[PlaybookWatchFact], handled| {
        route
            .watch_return(&steps, &answers, 3, facts, handled)
            .map(|back| {
                (
                    back.target,
                    back.reasons.len(),
                    back.latest_fact_at_epoch_ms,
                )
            })
    };
    use PlaybookWatchReasonKind::{CiFailed, MergeConflict};
    // What was there when the step said yes does not count.
    assert_eq!(back(&[fact(CiFailed, 10)], 0), None);
    assert_eq!(back(&[fact(CiFailed, 15)], 0), Some((1, 1, 15)));
    // Nor what the Task was already moved for.
    assert_eq!(back(&[fact(CiFailed, 15)], 15), None);
    assert_eq!(
        back(
            &[
                fact(CiFailed, 30),
                fact(MergeConflict, 25),
                fact(CiFailed, 9)
            ],
            15
        ),
        Some((1, 2, 30))
    );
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
                0,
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
        latest_fact_at_epoch_ms: 60,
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
