pub const TASK_SOURCE_NAME_MAX_BYTES: usize = 80;
pub const TASK_SOURCE_SITE_MAX_BYTES: usize = 2_048;
pub const TASK_SOURCE_JQL_MAX_BYTES: usize = 4_096;
pub const TASK_SOURCE_BOARD_NAME_MAX_BYTES: usize = 256;
pub const TASK_SOURCE_BOARDS_MAX: usize = 10;
pub const TASK_SOURCE_STATUSES_MAX: usize = 100;
pub const TASK_SOURCE_IGNORED_MAX: usize = 500;
pub const TASK_SOURCE_EXTERNAL_ID_MAX_BYTES: usize = 64;
pub const TASK_SOURCES_PER_PROJECT_MAX: usize = 16;
pub const TASK_SOURCE_REFRESH_MIN_SECONDS: u64 = 60;
pub const TASK_SOURCE_REFRESH_MAX_SECONDS: u64 = 86_400;
pub const TASK_SOURCE_AUTO_IMPORT_ACTIVE_TASK_LIMIT_DEFAULT: u64 = 5;
pub const TASK_SOURCE_AUTO_IMPORT_ACTIVE_TASK_LIMIT_MAX: u64 = 50;
pub const TASK_SOURCE_TRACKED_BRANCHES_MAX: usize = 10;
pub const TASK_SOURCE_TRACKED_BRANCH_MAX_BYTES: usize = 255;
/// The fixed site of a GitHub pull-request source. Its repository comes from
/// the Project's Git remotes when it refreshes, never from configuration.
pub const GITHUB_PULL_REQUEST_SITE_BASE_URL: &str = "https://github.com";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskSourceProvider {
    Jira,
    /// Open pull requests of the Project's GitHub repository whose base
    /// branch is one of the source's tracked branches.
    GithubPullRequests,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TaskSourceScope {
    All,
    AssignedToMe,
    // Kept only so state written by the earlier single-board preview remains
    // readable. New commands store boards in `TaskSourceConfiguration::boards`
    // and use `All` for board-only sources.
    Board {
        board_id: String,
        board_name: String,
    },
    Jql {
        jql: String,
    },
}

impl TaskSourceScope {
    pub fn is_valid(&self) -> bool {
        match self {
            Self::All | Self::AssignedToMe => true,
            Self::Board {
                board_id,
                board_name,
            } => {
                valid_board_id(board_id)
                    && !board_name.trim().is_empty()
                    && board_name.len() <= TASK_SOURCE_BOARD_NAME_MAX_BYTES
                    && !board_name.bytes().any(|byte| byte.is_ascii_control())
            }
            Self::Jql { jql } => {
                !jql.trim().is_empty()
                    && jql.len() <= TASK_SOURCE_JQL_MAX_BYTES
                    && !jql.bytes().any(|byte| byte.is_ascii_control())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TaskSourceBoardSelection {
    pub id: String,
    pub name: String,
}

impl TaskSourceBoardSelection {
    pub fn is_valid(&self) -> bool {
        valid_board_id(&self.id)
            && !self.name.trim().is_empty()
            && self.name.len() <= TASK_SOURCE_BOARD_NAME_MAX_BYTES
            && !self.name.bytes().any(|byte| byte.is_ascii_control())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TaskSourceStatusSelection {
    pub id: String,
    pub name: String,
}

impl TaskSourceStatusSelection {
    pub fn is_valid(&self) -> bool {
        valid_board_id(&self.id)
            && !self.name.trim().is_empty()
            && self.name.len() <= TASK_SOURCE_BOARD_NAME_MAX_BYTES
            && !self.name.bytes().any(|byte| byte.is_ascii_control())
    }
}

fn valid_board_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 20
        && value.as_bytes()[0] != b'0'
        && value.bytes().all(|byte| byte.is_ascii_digit())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskSourceImportPolicy {
    Review,
    AutoAdd,
}

/// How a managed worktree branch is named for a Task imported from this
/// source. `IssueKey` uses the exact issue key, so repository conventions that
/// require `<KEY>` branches match the Task branch that PR composition follows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskSourceBranchNaming {
    #[default]
    Title,
    IssueKey,
}

/// Returns the issue key when it is a plain Jira key that is also a portable
/// single-component branch name, such as `UKIE-931`.
pub fn issue_key_branch_name(external_ref: &str) -> Option<&str> {
    let (project, number) = external_ref.split_once('-')?;
    let project_valid = project.len() <= 32
        && project
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_uppercase)
        && project
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_');
    let number_valid = (1..=16).contains(&number.len())
        && !number.starts_with('0')
        && number.bytes().all(|byte| byte.is_ascii_digit());
    (project_valid && number_valid).then_some(external_ref)
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TaskSourceConfiguration {
    pub id: String,
    pub project_id: String,
    pub provider: TaskSourceProvider,
    pub name: String,
    pub enabled: bool,
    pub generation: u64,
    pub site_base_url: String,
    pub scope: TaskSourceScope,
    #[serde(default)]
    pub boards: Vec<TaskSourceBoardSelection>,
    #[serde(default)]
    pub statuses: Vec<TaskSourceStatusSelection>,
    pub import_policy: TaskSourceImportPolicy,
    pub auto_import_active_task_limit: u64,
    pub refresh_interval_seconds: u64,
    #[serde(default)]
    pub ignored_external_ids: Vec<String>,
    #[serde(default)]
    pub branch_naming: TaskSourceBranchNaming,
    /// Base branches a GitHub pull-request source follows. Always empty for
    /// Jira, and then omitted so stored Jira sources keep their exact shape.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracked_branches: Vec<String>,
    /// Whether a GitHub pull-request source publishes its Tasks' Playbook
    /// verdicts back to each pull request as commit statuses and one comment.
    /// Off by default and always off for Jira; omitted when off, so stored
    /// sources keep their exact shape.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub publish_verdicts: bool,
    /// Whether the Project works only on changes of the developers an admin
    /// turned on. Off by default and always off for Jira; omitted when off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub only_enabled_developers: bool,
    pub created_at_epoch_ms: u64,
    pub updated_at_epoch_ms: u64,
}

impl TaskSourceConfiguration {
    pub fn is_valid(&self) -> bool {
        !self.id.trim().is_empty()
            && self.id.len() <= 64
            && !self.project_id.trim().is_empty()
            && !self.name.trim().is_empty()
            && self.name.len() <= TASK_SOURCE_NAME_MAX_BYTES
            && self.provider_shape_is_valid()
            && self.scope.is_valid()
            && self.boards.len() <= TASK_SOURCE_BOARDS_MAX
            && self.boards.iter().enumerate().all(|(index, board)| {
                board.is_valid()
                    && !self.boards[index + 1..]
                        .iter()
                        .any(|candidate| candidate.id == board.id)
            })
            && self.statuses.len() <= TASK_SOURCE_STATUSES_MAX
            && self.statuses.iter().enumerate().all(|(index, status)| {
                status.is_valid()
                    && !self.statuses[index + 1..]
                        .iter()
                        .any(|candidate| candidate.id == status.id)
            })
            && (self.statuses.is_empty() || !self.boards.is_empty())
            && (!matches!(self.scope, TaskSourceScope::Board { .. }) || self.boards.is_empty())
            && (1..=TASK_SOURCE_AUTO_IMPORT_ACTIVE_TASK_LIMIT_MAX)
                .contains(&self.auto_import_active_task_limit)
            && (TASK_SOURCE_REFRESH_MIN_SECONDS..=TASK_SOURCE_REFRESH_MAX_SECONDS)
                .contains(&self.refresh_interval_seconds)
            && self.generation > 0
            && self.created_at_epoch_ms > 0
            && self.updated_at_epoch_ms >= self.created_at_epoch_ms
            && self.ignored_external_ids.len() <= TASK_SOURCE_IGNORED_MAX
            && self
                .ignored_external_ids
                .iter()
                .enumerate()
                .all(|(index, value)| {
                    !value.trim().is_empty()
                        && value.len() <= TASK_SOURCE_EXTERNAL_ID_MAX_BYTES
                        && !value.bytes().any(|byte| byte.is_ascii_control())
                        && !self.ignored_external_ids[index + 1..].contains(value)
                })
    }
}

impl TaskSourceConfiguration {
    fn provider_shape_is_valid(&self) -> bool {
        match self.provider {
            TaskSourceProvider::Jira => {
                valid_site_base_url_shape(&self.site_base_url)
                    && self.tracked_branches.is_empty()
                    && !self.publish_verdicts
                    && !self.only_enabled_developers
            }
            TaskSourceProvider::GithubPullRequests => {
                self.site_base_url == GITHUB_PULL_REQUEST_SITE_BASE_URL
                    && self.scope == TaskSourceScope::All
                    && self.boards.is_empty()
                    && self.statuses.is_empty()
                    && self.branch_naming == TaskSourceBranchNaming::Title
                    && !self.tracked_branches.is_empty()
                    && self.tracked_branches.len() <= TASK_SOURCE_TRACKED_BRANCHES_MAX
                    && self
                        .tracked_branches
                        .iter()
                        .enumerate()
                        .all(|(index, branch)| {
                            valid_tracked_branch_name(branch)
                                && !self.tracked_branches[index + 1..].contains(branch)
                        })
            }
        }
    }
}

/// A plain Git branch name as GitHub reports a pull request's base: no
/// surrounding whitespace, control characters, or option-like prefix.
pub fn valid_tracked_branch_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= TASK_SOURCE_TRACKED_BRANCH_MAX_BYTES
        && value.trim() == value
        && !value.starts_with('-')
        && !value.starts_with("refs/")
        && !value.chars().any(char::is_control)
}

/// A full Git commit object ID as TermLoop stores it: 40 (SHA-1) or 64
/// (SHA-256) lowercase hex digits.
pub fn valid_commit_oid(value: &str) -> bool {
    matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// `owner/repository` of an exact
/// `https://github.com/<owner>/<repository>/pull/<number>` URL, in the case the
/// URL spells it. GitHub repository names are case-insensitive, so callers
/// compare the result with `eq_ignore_ascii_case`.
pub fn github_pull_request_repository(url: &str) -> Option<&str> {
    let path = url
        .strip_prefix(GITHUB_PULL_REQUEST_SITE_BASE_URL)?
        .strip_prefix('/')?;
    let (repository, number) = path.rsplit_once("/pull/")?;
    let (owner, name) = repository.split_once('/')?;
    let segment = |value: &str| {
        !value.is_empty()
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    };
    (segment(owner)
        && segment(name)
        && !number.is_empty()
        && !number.starts_with('0')
        && number.bytes().all(|byte| byte.is_ascii_digit()))
    .then_some(repository)
}

fn valid_site_base_url_shape(value: &str) -> bool {
    let Some(host) = value.strip_prefix("https://") else {
        return false;
    };
    host.len() > ".atlassian.net".len()
        && value.len() <= TASK_SOURCE_SITE_MAX_BYTES
        && host.ends_with(".atlassian.net")
        && !host.contains(['/', '?', '#', '@'])
        && host.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'-')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn configuration() -> TaskSourceConfiguration {
        TaskSourceConfiguration {
            id: "source-1".into(),
            project_id: "project-1".into(),
            provider: TaskSourceProvider::Jira,
            name: "Assigned Jira work".into(),
            enabled: true,
            generation: 1,
            site_base_url: "https://example.atlassian.net".into(),
            scope: TaskSourceScope::AssignedToMe,
            boards: vec![],
            statuses: vec![],
            import_policy: TaskSourceImportPolicy::Review,
            auto_import_active_task_limit: TASK_SOURCE_AUTO_IMPORT_ACTIVE_TASK_LIMIT_DEFAULT,
            refresh_interval_seconds: 900,
            ignored_external_ids: vec![],
            branch_naming: TaskSourceBranchNaming::Title,
            tracked_branches: vec![],
            publish_verdicts: false,
            only_enabled_developers: false,
            created_at_epoch_ms: 1,
            updated_at_epoch_ms: 1,
        }
    }

    fn pull_request_configuration() -> TaskSourceConfiguration {
        TaskSourceConfiguration {
            provider: TaskSourceProvider::GithubPullRequests,
            name: "Pull requests".into(),
            site_base_url: GITHUB_PULL_REQUEST_SITE_BASE_URL.into(),
            scope: TaskSourceScope::All,
            tracked_branches: vec!["main".into(), "release/2.0".into()],
            ..configuration()
        }
    }

    #[test]
    fn a_commit_oid_is_a_full_lowercase_sha1_or_sha256() {
        assert!(valid_commit_oid(&"a".repeat(40)));
        assert!(valid_commit_oid(&"0".repeat(64)));
        for bad in ["", "abc", &"A".repeat(40), &"a".repeat(41), &"g".repeat(40)] {
            assert!(!valid_commit_oid(bad), "{bad}");
        }
    }

    #[test]
    fn pull_request_sources_need_bounded_unique_tracked_branches_and_no_jira_shape() {
        assert!(pull_request_configuration().is_valid());
        let mut invalid = pull_request_configuration();
        invalid.tracked_branches.clear();
        assert!(!invalid.is_valid());
        let mut invalid = pull_request_configuration();
        invalid.tracked_branches = vec!["main".into(), "main".into()];
        assert!(!invalid.is_valid());
        let mut invalid = pull_request_configuration();
        invalid.tracked_branches = (0..=TASK_SOURCE_TRACKED_BRANCHES_MAX)
            .map(|index| format!("b{index}"))
            .collect();
        assert!(!invalid.is_valid());
        for bad in [" main", "-x", "refs/heads/main", "a\nb", ""] {
            let mut invalid = pull_request_configuration();
            invalid.tracked_branches = vec![bad.into()];
            assert!(!invalid.is_valid(), "{bad:?}");
        }
        let mut invalid = pull_request_configuration();
        invalid.site_base_url = "https://example.atlassian.net".into();
        assert!(!invalid.is_valid());
        let mut invalid = pull_request_configuration();
        invalid.scope = TaskSourceScope::AssignedToMe;
        assert!(!invalid.is_valid());
        let mut invalid = pull_request_configuration();
        invalid.boards = vec![TaskSourceBoardSelection {
            id: "84".into(),
            name: "Payments".into(),
        }];
        assert!(!invalid.is_valid());
        let mut jira_with_branches = configuration();
        jira_with_branches.tracked_branches = vec!["main".into()];
        assert!(!jira_with_branches.is_valid());
        let mut publishing = pull_request_configuration();
        publishing.publish_verdicts = true;
        assert!(publishing.is_valid());
        let mut jira_publishing = configuration();
        jira_publishing.publish_verdicts = true;
        assert!(!jira_publishing.is_valid(), "a Jira source never publishes");
        let mut choosing = pull_request_configuration();
        choosing.only_enabled_developers = true;
        assert!(choosing.is_valid());
        let mut jira_choosing = configuration();
        jira_choosing.only_enabled_developers = true;
        assert!(!jira_choosing.is_valid(), "a Jira issue has no author");
    }

    #[test]
    fn issue_key_branch_names_accept_only_plain_jira_keys() {
        assert_eq!(issue_key_branch_name("UKIE-931"), Some("UKIE-931"));
        assert_eq!(issue_key_branch_name("AB_2-7"), Some("AB_2-7"));
        for invalid in [
            "ukie-931",
            "UKIE-0931",
            "UKIE-",
            "-1",
            "2UK-1",
            "UK-1-MASTER",
            "UK/X-1",
            "UKIE-93a",
        ] {
            assert_eq!(issue_key_branch_name(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn validates_bounded_task_source_configuration() {
        assert!(configuration().is_valid());
        let mut invalid = configuration();
        invalid.scope = TaskSourceScope::Jql { jql: "  ".into() };
        assert!(!invalid.is_valid());
        let mut board = configuration();
        board.boards = vec![TaskSourceBoardSelection {
            id: "84".into(),
            name: "Payments".into(),
        }];
        assert!(board.is_valid());
        board.boards[0].id = "0".into();
        assert!(!board.is_valid());
        let mut duplicate = configuration();
        duplicate.boards = vec![
            TaskSourceBoardSelection {
                id: "84".into(),
                name: "Payments".into(),
            },
            TaskSourceBoardSelection {
                id: "84".into(),
                name: "Duplicate".into(),
            },
        ];
        assert!(!duplicate.is_valid());
        let mut statuses_without_board = configuration();
        statuses_without_board.statuses = vec![TaskSourceStatusSelection {
            id: "10000".into(),
            name: "In Progress".into(),
        }];
        assert!(!statuses_without_board.is_valid());
        statuses_without_board.boards = vec![TaskSourceBoardSelection {
            id: "84".into(),
            name: "Payments".into(),
        }];
        assert!(statuses_without_board.is_valid());
        let mut invalid = configuration();
        invalid.site_base_url = "https://user@example.atlassian.net".into();
        assert!(!invalid.is_valid());
        let mut invalid = configuration();
        invalid.site_base_url = "https://example.com".into();
        assert!(!invalid.is_valid());
        let mut invalid = configuration();
        invalid.site_base_url = "https://example.atlassian.net/path".into();
        assert!(!invalid.is_valid());
        let mut invalid = configuration();
        invalid.auto_import_active_task_limit = 0;
        assert!(!invalid.is_valid());
        let mut invalid = configuration();
        invalid.auto_import_active_task_limit = TASK_SOURCE_AUTO_IMPORT_ACTIVE_TASK_LIMIT_MAX + 1;
        assert!(!invalid.is_valid());
    }

    #[test]
    fn github_pull_request_repository_accepts_only_exact_pull_request_urls() {
        assert_eq!(
            github_pull_request_repository("https://github.com/Acme/Widgets.rs/pull/42"),
            Some("Acme/Widgets.rs")
        );
        for url in [
            "http://github.com/acme/widgets/pull/42",
            "https://github.com.evil/acme/widgets/pull/42",
            "https://github.comacme/widgets/pull/42",
            "https://github.com/acme/pull/42",
            "https://github.com/acme/widgets/extra/pull/42",
            "https://github.com/acme/wid gets/pull/42",
            "https://github.com/acme/widgets/pull/",
            "https://github.com/acme/widgets/pull/042",
            "https://github.com/acme/widgets/pull/42?x=1",
            "https://github.com/acme/widgets/pull/42/files",
            "https://github.com//widgets/pull/42",
        ] {
            assert_eq!(github_pull_request_repository(url), None, "{url}");
        }
    }
}
