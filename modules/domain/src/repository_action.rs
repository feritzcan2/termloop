//! What an agent action that works with the repository leaves on GitHub.

use serde::{Deserialize, Serialize};

/// The most pull requests one run of an agent action may open.
pub const AGENT_PULL_REQUESTS_MAX: usize = 5;
/// The most commits one branch of such an agent may add.
pub const AGENT_BRANCH_COMMITS_MAX: usize = 50;

/// A pull request an agent action opened. Its branch and commits prove later
/// that it is this server's own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookAgentPullRequest {
    /// `owner/name` on GitHub.
    pub repository: String,
    pub number: u64,
    pub branch: String,
    pub base_branch: String,
    /// Every commit it added, the newest first.
    pub commits: Vec<String>,
}

impl PlaybookAgentPullRequest {
    pub fn is(&self, repository: &str, number: u64) -> bool {
        self.number == number && self.repository.eq_ignore_ascii_case(repository)
    }

    pub fn url(&self) -> String {
        format!(
            "https://github.com/{}/pull/{}",
            self.repository, self.number
        )
    }

    pub(crate) fn is_valid(&self) -> bool {
        self.number > 0
            && crate::pull_request_action::valid_repository(&self.repository)
            && crate::is_agent_action_branch(&self.branch)
            && crate::valid_tracked_branch_name(&self.branch)
            && crate::valid_tracked_branch_name(&self.base_branch)
            && (1..=AGENT_BRANCH_COMMITS_MAX).contains(&self.commits.len())
            && self
                .commits
                .iter()
                .all(|commit| crate::valid_commit_oid(commit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_kept_only_with_a_branch_a_workflow_makes_and_its_commits() {
        let opened = PlaybookAgentPullRequest {
            repository: "acme/widgets".into(),
            number: 7,
            branch: "termloop/workflow-action-1-pick".into(),
            base_branch: "main".into(),
            commits: vec!["a".repeat(40)],
        };
        assert!(opened.is_valid());
        assert!(opened.is("ACME/widgets", 7));
        assert_eq!(opened.url(), "https://github.com/acme/widgets/pull/7");
        for broken in [
            PlaybookAgentPullRequest {
                branch: "main".into(),
                ..opened.clone()
            },
            PlaybookAgentPullRequest {
                commits: Vec::new(),
                ..opened.clone()
            },
            PlaybookAgentPullRequest {
                number: 0,
                ..opened.clone()
            },
        ] {
            assert!(!broken.is_valid(), "{broken:?}");
        }
    }
}
