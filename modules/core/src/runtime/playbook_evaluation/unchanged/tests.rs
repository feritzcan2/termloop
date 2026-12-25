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
        repository_rules: termloop_invocation::RepositoryRules::None,
        way: None,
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
        facts.0.standing = standing;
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
    facts.0.follows_branch = true;
    assert_eq!(stands_until(&answer(blocked, None, None), &facts), slow);
}

fn outside_agent(tools: &[&str]) -> PlaybookEvaluatorTaskContext {
    PlaybookEvaluatorTaskContext {
        team_agent: Some(termloop_invocation::PlaybookEvaluatorTeamAgent {
            name: "Usage Checker".into(),
            instructions: "Look for calls.".into(),
            outside_tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
        }),
        ..context()
    }
}

#[test]
fn an_agents_outside_tools_are_part_of_the_question() {
    let facts = |tools: &[&str]| AnswerFacts::of(&outside_agent(tools), &"agent", &Value::Null);
    assert!(facts(&["mcp__logs__query"]).still_hold(&facts(&["mcp__logs__query"])));
    assert!(!facts(&[]).still_hold(&facts(&["mcp__logs__query"])));
    assert!(!facts(&["mcp__logs__query"]).still_hold(&facts(&["mcp__logs__list"])));
}

#[test]
fn what_an_agent_could_not_find_outside_yet_stands_only_until_its_next_look() {
    const WAIT: u64 = 10 * 60 * 1_000;
    let answer = |verdict: &str, kind: Option<&str>, due: Option<u64>| {
        serde_json::from_value::<PlaybookStepProgress>(json!({
            "taskId": "task", "milestoneId": "review", "routineId": "routine",
            "verdict": verdict, "decidedAtEpochMs": 1_000, "backoffDelayMs": WAIT,
            "waitingOn": kind.map(|kind| json!({"kind": kind})), "dueAtEpochMs": due,
        }))
        .unwrap()
    };
    let facts = |tools: &[&str]| AnswerFacts::of(&outside_agent(tools), &"agent", &Value::Null);
    let outside = facts(&["mcp__logs__query"]);
    let until = |verdict, kind, due| stands_until(&answer(verdict, kind, due), &outside);
    assert_eq!(until("waiting", None, None), Some(1_000 + WAIT));
    assert_eq!(
        until("waiting", Some("pullRequest"), None),
        Some(1_000 + WAIT)
    );
    assert_eq!(
        until("blocked", Some("connector"), None),
        Some(1_000 + WAIT)
    );
    // The time the agent named, but never a tight loop, and not one that was
    // over before it answered.
    let near = 1_000 + DUE_MIN_SPACING_MS;
    assert_eq!(until("waiting", None, Some(near + 7)), Some(near + 7));
    assert_eq!(until("waiting", None, Some(1_001)), Some(near));
    assert_eq!(until("waiting", None, Some(900)), Some(1_000 + WAIT));
    // A no about the change waits for the change, as everybody's does.
    assert_eq!(until("blocked", None, None), None);
    assert_eq!(until("blocked", Some("agentWork"), None), None);
    // Without outside tools nothing is different.
    assert_eq!(
        stands_until(&answer("waiting", None, None), &facts(&[])),
        Some(1_000 + WATCHED_WAIT_FALLBACK_DELAY_MS)
    );
}

/// Moves the stored answers and what they were given for into the past.
pub(crate) fn backdate_answers(runtime: &mut CoreRuntime, project_id: &str, by_ms: u64) {
    let mut answers = runtime.store.playbook_step_progress().to_vec();
    for answer in &mut answers {
        answer.decided_at_epoch_ms -= by_ms;
        answer.next_attempt_at_epoch_ms = answer.next_attempt_at_epoch_ms.map(|at| at - by_ms);
    }
    let revision = runtime.store.revision();
    runtime
        .store
        .record_playbook_step_progress(&runtime.write_authority, project_id, answers, revision)
        .unwrap();
    for kept in runtime.answered_steps().values_mut() {
        kept.decided_at_epoch_ms -= by_ms;
    }
}

#[test]
fn a_no_that_may_still_need_its_fixer_is_asked_again_after_a_restart() {
    use crate::companion_integrations::playbook_runtime::tests::{
        pipeline_runtime, report_wait_on,
    };
    let (mut runtime, root, project_id) = pipeline_runtime();
    report_wait_on(
        &mut runtime,
        &project_id,
        "check",
        "No.",
        None,
        None,
        1_000_000,
    );
    let mut answer = runtime.store.playbook_step_progress()[0].clone();
    answer.verdict = PlaybookStepVerdict::Blocked;
    answer.answered_for = Some(PlaybookAnsweredFor {
        question: 1,
        pull_request: None,
        ci_results: None,
        review_feedback: None,
        standing: None,
        follows_branch: false,
        asks_outside: false,
    });
    let revision = runtime.store.revision();
    runtime
        .store
        .record_playbook_step_progress(
            &runtime.write_authority,
            &project_id,
            vec![answer],
            revision,
        )
        .unwrap();
    runtime.playbook_evaluation = Default::default();
    assert_eq!(runtime.answered_steps().len(), 1);
    let mut playbook = runtime
        .store
        .playbook_for_project(&project_id)
        .unwrap()
        .clone();
    playbook.revision += 1;
    playbook.milestones[0].fixer_team_agent_id = Some("code-fixer".into());
    let revision = runtime.store.revision();
    runtime
        .store
        .set_playbook_configuration(&runtime.write_authority, playbook, revision)
        .unwrap();
    runtime.playbook_evaluation = Default::default();
    assert!(runtime.answered_steps().is_empty());
    std::fs::remove_dir_all(root).unwrap();
}
