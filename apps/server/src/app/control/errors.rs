use termloop_contract::current as protocol;
use termloop_contract::current::{ControlResponse, ErrorCode, ProtocolError, ProtocolErrorDetails};
use termloop_core::{CoreError, SourceControlRefusal};

pub(in crate::app::control) fn response_error(
    id: String,
    code: ErrorCode,
    message: &str,
) -> ControlResponse {
    ControlResponse {
        id,
        ok: false,
        result: None,
        error: Some(ProtocolError {
            code,
            message: message.to_owned(),
            details: None,
            playbook_exit: None,
        }),
    }
}

pub(in crate::app::control) fn response_conflict(
    id: String,
    details: ProtocolErrorDetails,
    message: &str,
) -> ControlResponse {
    ControlResponse {
        id,
        ok: false,
        result: None,
        error: Some(ProtocolError {
            code: ErrorCode::Conflict,
            message: message.to_owned(),
            details: Some(details),
            playbook_exit: None,
        }),
    }
}

/// A Playbook whose exits cannot be walked: the same code as any other
/// invalid document, with details that name the step.
pub(in crate::app::control) fn playbook_exit_error_response(
    id: String,
    problem: &termloop_core::PlaybookExitProblem,
) -> ControlResponse {
    use termloop_core::{PlaybookExitProblemKind as Kind, PlaybookStepAnswer};
    let kind = match problem.kind {
        Kind::UnknownStep => Some(protocol::PlaybookExitProblem::UnknownStep),
        Kind::SameStep => Some(protocol::PlaybookExitProblem::SameStep),
        Kind::Unreachable => Some(protocol::PlaybookExitProblem::Unreachable),
        Kind::NeverDone => Some(protocol::PlaybookExitProblem::NeverDone),
        // The contract has no code for it; the message names the step.
        Kind::LeavesLine => None,
    };
    let exit = kind.map(|kind| protocol::PlaybookExitProblemDto {
        problem: kind,
        milestone_id: problem.milestone_id.clone(),
        answer: problem.answer.map(|answer| match answer {
            PlaybookStepAnswer::Yes => protocol::PlaybookStepAnswer::Yes,
            PlaybookStepAnswer::No => protocol::PlaybookStepAnswer::No,
        }),
    });
    ControlResponse {
        id,
        ok: false,
        result: None,
        error: Some(ProtocolError {
            code: ErrorCode::InvalidMessage,
            message: problem.to_string(),
            details: None,
            playbook_exit: exit,
        }),
    }
}

pub(in crate::app::control) fn git_observation_error_response(
    id: String,
    error: CoreError,
) -> ControlResponse {
    let (code, message) = match error {
        CoreError::GitUnsupportedVersion => {
            (ErrorCode::UnsupportedVersion, "Git version is unsupported")
        }
        CoreError::GitUnavailable => (ErrorCode::OperationFailed, "Git is unavailable"),
        CoreError::RepositoryPermissionDenied => (
            ErrorCode::OperationFailed,
            "repository permission was denied",
        ),
        CoreError::GitObservationTimedOut => {
            (ErrorCode::OperationFailed, "Git observation timed out")
        }
        CoreError::GitObservationOutputBound => (
            ErrorCode::OperationFailed,
            "Git observation exceeded its output bound",
        ),
        CoreError::CorruptRepository => {
            (ErrorCode::OperationFailed, "repository metadata is corrupt")
        }
        CoreError::UnsupportedRepository => (
            ErrorCode::OperationFailed,
            "repository format is unsupported",
        ),
        CoreError::RepositoryUnavailable => {
            (ErrorCode::OperationFailed, "repository is unavailable")
        }
        CoreError::RemoteUnavailable => (
            ErrorCode::OperationFailed,
            "remote branch could not be fetched",
        ),
        _ => unreachable!("non-Git error passed to Git response mapper"),
    };
    response_error(id, code, message)
}

/// Fixed wire copy for each Source Control refusal. Git's own output can echo
/// remote URLs, hook text, or paths, so none of it reaches the client.
pub(in crate::app::control) fn source_control_refusal(
    reason: SourceControlRefusal,
) -> (ErrorCode, &'static str) {
    use SourceControlRefusal as Refusal;
    match reason {
        Refusal::ObservationStale => (
            ErrorCode::Conflict,
            "the changes moved since they were listed; refresh and try again",
        ),
        Refusal::EntriesNotApplicable => (
            ErrorCode::Conflict,
            "that action does not apply to the selected changes",
        ),
        Refusal::NothingToCommit => (ErrorCode::Conflict, "there are no staged changes to commit"),
        Refusal::EmptyMessage => (ErrorCode::Conflict, "enter a commit message"),
        Refusal::IdentityMissing => (
            ErrorCode::OperationFailed,
            "Git has no author identity; set user.name and user.email",
        ),
        Refusal::SigningFailed => (ErrorCode::OperationFailed, "the commit could not be signed"),
        Refusal::CommitRejected => (
            ErrorCode::OperationFailed,
            "the commit was rejected, possibly by a hook",
        ),
        Refusal::UnmergedPaths => (ErrorCode::Conflict, "resolve the merge conflicts first"),
        Refusal::PushRejected => (
            ErrorCode::Conflict,
            "the remote rejected the push; pull first",
        ),
        Refusal::PullNotFastForward => (
            ErrorCode::Conflict,
            "the branch has diverged from its upstream and cannot fast-forward",
        ),
        Refusal::LocalChangesWouldBeOverwritten => (
            ErrorCode::Conflict,
            "local changes would be overwritten; commit or discard them first",
        ),
        Refusal::NoUpstream => (ErrorCode::Conflict, "the branch has no upstream"),
        Refusal::NoRemote => (
            ErrorCode::Conflict,
            "the repository has no single remote to publish to",
        ),
        Refusal::NoBranch => (ErrorCode::Conflict, "check out a branch first"),
        Refusal::RemoteUnavailable => (
            ErrorCode::OperationFailed,
            "the remote could not be reached or authenticated",
        ),
        Refusal::IndexLocked => (
            ErrorCode::Conflict,
            "another Git process is using this repository",
        ),
        Refusal::TimedOut => (ErrorCode::OperationFailed, "Git did not finish in time"),
    }
}

pub(in crate::app::control) fn error_response(id: &str, code: ErrorCode, message: &str) -> String {
    serde_json::to_string(&response_error(id.to_owned(), code, message))
        .expect("error response is serializable")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_conflicts_preserve_typed_holder_details() {
        let response = response_conflict(
            "request".into(),
            ProtocolErrorDetails::BranchHeldByTask {
                task_id: "holder-task".into(),
            },
            "branch held",
        );
        let error = response.error.unwrap();
        assert_eq!(error.code, ErrorCode::Conflict);
        assert_eq!(
            error.details,
            Some(ProtocolErrorDetails::BranchHeldByTask {
                task_id: "holder-task".into(),
            })
        );
    }

    #[test]
    fn git_observation_errors_use_stable_secret_free_wire_results() {
        let cases = [
            (
                CoreError::GitUnavailable,
                ErrorCode::OperationFailed,
                "Git is unavailable",
            ),
            (
                CoreError::GitUnsupportedVersion,
                ErrorCode::UnsupportedVersion,
                "Git version is unsupported",
            ),
            (
                CoreError::RepositoryPermissionDenied,
                ErrorCode::OperationFailed,
                "repository permission was denied",
            ),
            (
                CoreError::GitObservationTimedOut,
                ErrorCode::OperationFailed,
                "Git observation timed out",
            ),
            (
                CoreError::GitObservationOutputBound,
                ErrorCode::OperationFailed,
                "Git observation exceeded its output bound",
            ),
            (
                CoreError::CorruptRepository,
                ErrorCode::OperationFailed,
                "repository metadata is corrupt",
            ),
            (
                CoreError::UnsupportedRepository,
                ErrorCode::OperationFailed,
                "repository format is unsupported",
            ),
            (
                CoreError::RemoteUnavailable,
                ErrorCode::OperationFailed,
                "remote branch could not be fetched",
            ),
        ];
        for (error, code, message) in cases {
            let response = git_observation_error_response("request".into(), error);
            let error = response.error.unwrap();
            assert_eq!(error.code, code);
            assert_eq!(error.message, message);
            assert!(error.details.is_none());
        }
    }

    #[test]
    fn an_exit_that_cannot_be_walked_names_its_step_in_message_and_details() {
        let problem = termloop_core::PlaybookExitProblem {
            kind: termloop_core::PlaybookExitProblemKind::SameStep,
            milestone_id: "review".into(),
            title: "PR review".into(),
            answer: Some(termloop_core::PlaybookStepAnswer::No),
        };
        let error = playbook_exit_error_response("request".into(), &problem)
            .error
            .unwrap();
        assert_eq!(error.code, ErrorCode::InvalidMessage);
        assert_eq!(error.message, "onNo of step \"PR review\" goes to itself");
        assert_eq!(
            serde_json::to_value(error.playbook_exit).unwrap(),
            serde_json::json!({
                "problem": "sameStep",
                "milestoneId": "review",
                "answer": "no",
            })
        );
    }

    #[test]
    fn an_exit_into_another_line_names_its_step_in_the_message() {
        let problem = termloop_core::PlaybookExitProblem {
            kind: termloop_core::PlaybookExitProblemKind::LeavesLine,
            milestone_id: "verify".into(),
            title: "Live site works".into(),
            answer: Some(termloop_core::PlaybookStepAnswer::No),
        };
        let error = playbook_exit_error_response("request".into(), &problem)
            .error
            .unwrap();
        assert_eq!(error.code, ErrorCode::InvalidMessage);
        assert!(
            error
                .message
                .starts_with("onNo of step \"Live site works\" leads into another line")
        );
        assert!(error.playbook_exit.is_none());
    }
}
