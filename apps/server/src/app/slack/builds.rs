//! What a thread is told of the work its approval started: short, in fixed
//! words, and nothing an agent, a log, or GitHub said. An admin finds the
//! rest on the dashboard.

use termloop_core::slack::PostContent;
use termloop_core::{AgentWorkFailure, RequestBuildNews};

pub(super) fn post(news: RequestBuildNews) -> PostContent {
    PostContent::Build(match news {
        RequestBuildNews::Started => "The agent has started to build this.".into(),
        RequestBuildNews::Waits { reason } => waits(&reason),
        RequestBuildNews::Opened { number, url } => {
            return PostContent::PullRequest { number, url };
        }
        RequestBuildNews::NothingToChange => {
            "The agent ended without a change, so there is no pull request. An admin can see more on the TermLoop dashboard.".into()
        }
        RequestBuildNews::Cancelled => {
            "The build was cancelled on the TermLoop dashboard. An admin can start it again there."
                .into()
        }
        RequestBuildNews::Failed { failure } => format!(
            "The build failed: {} An admin can try again on the TermLoop dashboard.",
            failed(failure)
        ),
    })
}

/// By the names of `agentWork`'s reasons to wait.
fn waits(reason: &str) -> String {
    let because = match reason {
        "projectLimit" | "evaluationCapacity" | "tooManyOpen" => {
            return "The build waits for other work of this Project to end. It starts by itself."
                .into();
        }
        "engineRestarting" => {
            return "The build waits while the server's Docker restarts. It starts by itself."
                .into();
        }
        "engineMemory" => {
            return "The build waits until other builds leave enough memory. It starts by itself."
                .into();
        }
        "baseBranchNotTracked" => "the Project no longer follows the branch it should start from",
        "teamAgentMissing" => "the agent that should build it no longer exists",
        "teamAgentUnavailable" => "the agent that should build it cannot run on this server",
        "teamAgentCannotWrite" => "the agent that should build it may not write code",
        "githubUnavailable" => "GitHub cannot be reached",
        "repositoryUnavailable" => "the Project's repository on GitHub cannot be found",
        "runEnvironmentMissing" => "the Project has no run environment that is turned on",
        github if github.starts_with("github") => {
            "TermLoop's GitHub access is missing or does not allow it"
        }
        _ => "its workspace could not be prepared",
    };
    format!(
        "The build has not started yet: {because}. It starts by itself once that is solved; an admin can see more on the TermLoop dashboard."
    )
}

fn failed(failure: AgentWorkFailure) -> &'static str {
    match failure {
        AgentWorkFailure::AgentCouldNotStart => "the agent could not start.",
        AgentWorkFailure::TimedOut => "the agent ran out of time.",
        AgentWorkFailure::RunDiskLimit => "the agent used more disk space than it may.",
        AgentWorkFailure::SettingsChanged => {
            "the agent, its branch, or the Project's settings changed meanwhile."
        }
        AgentWorkFailure::SubmissionRefused => "the agent made no change that could be submitted.",
        AgentWorkFailure::BranchRefused | AgentWorkFailure::PushRefused => {
            "the change could not be pushed."
        }
        AgentWorkFailure::PushUnknown => "it is not known whether the change reached GitHub.",
        AgentWorkFailure::PullRequestNotOpened => {
            "the change is on its branch, but no pull request could be opened."
        }
        AgentWorkFailure::GithubUnavailable => "GitHub could not be reached.",
        AgentWorkFailure::ServerRestarted => "TermLoop restarted while the agent worked.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_are_said_in_words() {
        let said = |news| match post(news) {
            PostContent::Build(text) => text,
            other => panic!("{other:?}"),
        };
        for reason in [
            "projectLimit",
            "runEnvironmentMissing",
            "githubAppContentsRead",
            "runImageMissing",
            "one of tomorrow",
        ] {
            let text = said(RequestBuildNews::Waits {
                reason: reason.into(),
            });
            assert!(!text.contains(reason), "{text}");
        }
        let failed = said(RequestBuildNews::Failed {
            failure: AgentWorkFailure::ServerRestarted,
        });
        assert!(failed.contains("restarted") && failed.contains("try again"));
    }
}
