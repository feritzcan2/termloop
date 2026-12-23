use std::sync::{Arc, Mutex};

use termloop_providers::{FailedCheck, ReviewFeedback};

use super::*;
use crate::CoreRuntime;

/// Answers from memory and records what it was asked.
#[derive(Default)]
pub(crate) struct FakeWatch {
    pub(crate) pull_requests: Mutex<Vec<WatchedPullRequest>>,
    pub(crate) failure: Mutex<Option<ProviderFailure>>,
    pub(crate) asked: Mutex<Vec<String>>,
}

impl PullRequestWatchSource for FakeWatch {
    fn watched_pull_requests(
        &self,
        repository: &GitHubRepository,
        numbers: &[u64],
    ) -> Result<Vec<WatchedPullRequest>, ProviderFailure> {
        self.asked
            .lock()
            .unwrap()
            .push(format!("{} {numbers:?}", repository.name));
        if let Some(failure) = *self.failure.lock().unwrap() {
            return Err(failure);
        }
        Ok(self
            .pull_requests
            .lock()
            .unwrap()
            .iter()
            .filter(|read| numbers.contains(&read.number))
            .cloned()
            .collect())
    }

    fn review_feedback_texts(
        &self,
        _repository: &GitHubRepository,
        ids: &[String],
    ) -> Result<Vec<(String, String)>, ProviderFailure> {
        self.asked
            .lock()
            .unwrap()
            .push(format!("texts {}", ids.join(",")));
        Ok(ids
            .iter()
            .map(|id| (id.clone(), format!("text of {id}")))
            .collect())
    }
}

/// Pull request 7 at `head` with nothing wrong.
pub(crate) fn healthy(head: &str) -> WatchedPullRequest {
    WatchedPullRequest {
        number: 7,
        open: true,
        head_oid: Some(head.into()),
        conflicting: Some(false),
        failed_checks: Vec::new(),
        feedback: Vec::new(),
    }
}

pub(crate) fn failed(name: &str, failed_at_epoch_ms: u64) -> FailedCheck {
    FailedCheck {
        name: name.into(),
        failed_at_epoch_ms,
    }
}

pub(crate) fn feedback(id: &str, kind: ReviewFeedbackKind, at: u64) -> ReviewFeedback {
    ReviewFeedback {
        id: id.into(),
        kind,
        author: "reviewer".into(),
        given_at_epoch_ms: at,
        path: (kind == ReviewFeedbackKind::Comment).then(|| "src/login.rs".into()),
        line: None,
        author_reply: false,
    }
}

pub(crate) fn install_watch(
    runtime: &mut CoreRuntime,
    pull_request: WatchedPullRequest,
) -> Arc<FakeWatch> {
    let source = Arc::new(FakeWatch {
        pull_requests: Mutex::new(vec![pull_request]),
        ..FakeWatch::default()
    });
    runtime.playbook_evaluation.workspaces.watch_source = Some(source.clone());
    source
}

#[test]
fn the_newest_feedback_is_read_with_its_text_oldest_first() {
    let mut read = healthy("a");
    read.feedback = (0..MAX_FEEDBACK_TEXTS as u64 + 1)
        .map(|at| feedback(&format!("c{at}"), ReviewFeedbackKind::Comment, at))
        .collect();
    let source = FakeWatch {
        pull_requests: Mutex::new(vec![read]),
        ..FakeWatch::default()
    };
    let PlaybookReviewFeedback::Read {
        items, complete, ..
    } = read_for_run(Some(&source), Some("acme/widgets"), Some(7)).feedback
    else {
        panic!("it was read");
    };
    assert!(!complete);
    assert_eq!(items.len(), MAX_FEEDBACK_TEXTS);
    assert_eq!(items[0].text.as_deref(), Some("text of c1"));
}

#[test]
fn a_failed_read_is_said_to_be_unavailable_and_no_feedback_asks_for_no_text() {
    let source = FakeWatch {
        pull_requests: Mutex::new(vec![healthy("a")]),
        ..FakeWatch::default()
    };
    assert_eq!(
        read_for_run(Some(&source), Some("acme/widgets"), Some(7)).feedback,
        PlaybookReviewFeedback::Read {
            conflicting: Some(false),
            complete: true,
            items: Vec::new()
        }
    );
    assert_eq!(*source.asked.lock().unwrap(), ["widgets [7]"]);
    *source.failure.lock().unwrap() = Some(ProviderFailure::RateLimited);
    for (repository, number) in [
        (Some("acme/widgets"), Some(7)),
        (Some("acme/widgets"), None),
        (None, Some(7)),
    ] {
        assert_eq!(
            read_for_run(Some(&source), repository, number).feedback,
            PlaybookReviewFeedback::Unavailable
        );
    }
}
