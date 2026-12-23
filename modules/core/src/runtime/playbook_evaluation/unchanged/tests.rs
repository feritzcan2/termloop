use super::*;
use termloop_domain::PlaybookWaitingOn;
use termloop_invocation::{
    PlaybookEvaluatorCheckout, PlaybookEvaluatorCiCheck, PlaybookEvaluatorCiLog,
    PlaybookReviewFeedbackItem, PlaybookReviewFeedbackKind,
};

fn context() -> PlaybookEvaluatorTaskContext {
    PlaybookEvaluatorTaskContext {
        milestone_title: "Review".into(),
        complete_when: "It is correct".into(),
        task_title: "Fix login".into(),
        task_brief: None,
        branch: None,
        pull_request_reference: Some("#7".into()),
        pull_request_url: None,
        pull_request_head_commit: None,
        checkout: PlaybookEvaluatorCheckout {
            commit: "a".repeat(40),
            base_commit: Some("b".repeat(40)),
            reason: PlaybookEvaluatorCheckoutReason::PullRequestHead,
        },
        ci_results: PlaybookEvaluatorCiResults::Reported {
            checks: vec![check("unit", PlaybookEvaluatorCiState::Queued)],
            complete: true,
        },
        pull_request: PlaybookPullRequest::Unavailable,
        github_cli: false,
        review_feedback: Some(PlaybookReviewFeedback::Read {
            conflicting: Some(false),
            items: vec![],
            complete: true,
        }),
        team_agent: None,
        run_environment: None,
        reading_only: false,
    }
}

fn check(name: &str, state: PlaybookEvaluatorCiState) -> PlaybookEvaluatorCiCheck {
    PlaybookEvaluatorCiCheck {
        name: name.into(),
        state,
        url: None,
        log: PlaybookEvaluatorCiLog::NotRead,
    }
}

/// Whether an answer given for `context()` still stands after `change`.
fn stands(change: impl FnOnce(&mut PlaybookEvaluatorTaskContext)) -> bool {
    let facts = |context: &_| AnswerFacts::of(context, &"agent", &Value::Null);
    let mut now = context();
    change(&mut now);
    facts(&context()).still_hold(&facts(&now))
}

#[test]
fn a_moving_base_branch_is_no_news_and_the_change_is() {
    assert!(stands(|now| {
        now.checkout.base_commit = Some("c".repeat(40));
        now.review_feedback = Some(PlaybookReviewFeedback::Read {
            conflicting: None,
            items: vec![],
            complete: true,
        });
    }));
    // Who reads the repository could not be told this time.
    assert!(stands(|now| now.github_cli = true));
    // A check that starts, and results that cannot be read.
    assert!(stands(|now| {
        now.ci_results = PlaybookEvaluatorCiResults::Reported {
            checks: vec![check("unit", PlaybookEvaluatorCiState::Running)],
            complete: true,
        };
    }));
    assert!(stands(|now| {
        now.ci_results = PlaybookEvaluatorCiResults::Unavailable;
        now.review_feedback = Some(PlaybookReviewFeedback::Unavailable);
    }));

    assert!(!stands(|now| now.checkout.commit = "d".repeat(40)));
    assert!(!stands(|now| now.complete_when = "It is tested".into()));
    assert!(!stands(|now| {
        now.ci_results = PlaybookEvaluatorCiResults::Reported {
            checks: vec![check("unit", PlaybookEvaluatorCiState::Failed)],
            complete: true,
        };
    }));
    assert!(!stands(|now| {
        now.review_feedback = Some(PlaybookReviewFeedback::Read {
            conflicting: Some(false),
            items: vec![PlaybookReviewFeedbackItem {
                kind: PlaybookReviewFeedbackKind::Comment,
                author: "reviewer".into(),
                path: None,
                line: None,
                text: Some("Please test this".into()),
            }],
            complete: true,
        });
    }));
    // The description that could not be read when the answer was given.
    assert!(!stands(|now| {
        now.pull_request = PlaybookPullRequest::Read {
            title: "Fix login".into(),
            description: String::new(),
            author: None,
            base_branch: "main".into(),
            head_branch: "feature/login".into(),
            draft: false,
            labels: vec![],
        };
    }));
    let of = |agent: &str| AnswerFacts::of(&context(), &agent, &Value::Null);
    assert!(!of("one").still_hold(&of("another")));
}

#[test]
fn a_review_decision_is_news_only_when_an_earlier_one_was_known() {
    let known = |standing| {
        let mut facts = AnswerFacts::of(&context(), &"agent", &Value::Null);
        facts.standing = standing;
        facts
    };
    assert!(!known(Some(1)).still_hold(&known(Some(2))));
    assert!(known(Some(1)).still_hold(&known(None)));
    assert!(known(None).still_hold(&known(Some(2))));
}

#[test]
fn only_a_no_about_the_change_stands_until_something_changes() {
    let answer = |verdict, kind: Option<PlaybookWaitingOnKind>, due| {
        let mut answer: PlaybookStepProgress = serde_json::from_value(json!({
            "taskId": "task", "milestoneId": "review", "routineId": "routine",
            "verdict": "blocked", "decidedAtEpochMs": 1_000,
        }))
        .unwrap();
        answer.verdict = verdict;
        answer.waiting_on = kind.map(|kind| PlaybookWaitingOn {
            kind,
            reference: None,
            watch_id: None,
        });
        answer.due_at_epoch_ms = due;
        answer
    };
    let mut facts = AnswerFacts::of(&context(), &"agent", &Value::Null);
    let slow = Some(1_000 + WATCHED_WAIT_FALLBACK_DELAY_MS);
    let blocked = PlaybookStepVerdict::Blocked;
    let author = Some(PlaybookWaitingOnKind::AgentWork);
    assert_eq!(stands_until(&answer(blocked, None, None), &facts), None);
    assert_eq!(stands_until(&answer(blocked, author, None), &facts), None);
    for kind in [
        PlaybookWaitingOnKind::Connector,
        PlaybookWaitingOnKind::Other,
        PlaybookWaitingOnKind::PullRequest,
    ] {
        assert_eq!(
            stands_until(&answer(blocked, Some(kind), None), &facts),
            slow
        );
    }
    let waiting = PlaybookStepVerdict::Waiting;
    assert_eq!(stands_until(&answer(waiting, None, None), &facts), slow);
    // The time the agent itself named counts when it is sooner.
    assert_eq!(
        stands_until(&answer(waiting, None, Some(5_000)), &facts),
        Some(5_000)
    );
    // A branch as it is now can change without any of the facts.
    facts.follows_branch = true;
    assert_eq!(stands_until(&answer(blocked, None, None), &facts), slow);
}
