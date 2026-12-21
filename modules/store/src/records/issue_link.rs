use termloop_domain::{IssueLink, IssueLinkProvider, IssueLinkSyncAuthority};

use super::super::{CoreWriteAuthority, Store, StoreError};

impl Store {
    pub fn insert_task_jira_issue_link(
        &mut self,
        _authority: &CoreWriteAuthority,
        link: IssueLink,
    ) -> Result<u64, StoreError> {
        if link.provider != IssueLinkProvider::Jira {
            return Err(StoreError::ConstraintViolation);
        }
        let previous = self.state.clone();
        insert_issue_link_record(
            &self.state.tasks,
            &self.state.task_source_configurations,
            &mut self.state.issue_links,
            link,
        )?;
        self.commit_or_restore(previous)
    }
}

/// A Jira link may be manual or source-owned; a pull-request link exists only
/// as the import record of a GitHub pull-request source.
pub(super) fn insert_issue_link_record(
    tasks: &[termloop_domain::TaskRecord],
    sources: &[termloop_domain::TaskSourceConfiguration],
    links: &mut Vec<IssueLink>,
    link: IssueLink,
) -> Result<(), StoreError> {
    let source_provider = |source_id: &str| {
        sources
            .iter()
            .find(|source| source.id == source_id)
            .map(|source| source.provider)
    };
    if link.sync_authority != IssueLinkSyncAuthority::None
        || link.external_ref.is_empty()
        || link.external_ref.len() > link.provider.external_ref_max_bytes()
        || link.source_id.as_ref().is_some_and(|source_id| {
            source_id.is_empty()
                || source_id.len() > 64
                || link.external_id.is_none()
                || link.external_updated_at.is_none()
                || source_provider(source_id) != Some(source_provider_for(link.provider))
        })
        || !head_oid_fits(&link)
        || (link.provider == IssueLinkProvider::PullRequest
            && (link.source_id.is_none()
                || link
                    .url
                    .as_deref()
                    .and_then(termloop_domain::github_pull_request_repository)
                    .is_none()))
        || link.external_id.as_ref().is_some_and(|external_id| {
            external_id.is_empty()
                || external_id.len() > termloop_domain::TASK_SOURCE_EXTERNAL_ID_MAX_BYTES
                || !external_id.bytes().all(|byte| byte.is_ascii_digit())
                || link.source_id.is_none()
        })
        || link.external_updated_at.as_ref().is_some_and(|updated_at| {
            updated_at.is_empty()
                || updated_at.len() > 128
                || updated_at.bytes().any(|byte| byte.is_ascii_control())
                || link.source_id.is_none()
                || link.external_id.is_none()
        })
        || link.url.as_ref().is_none_or(|url| {
            url.is_empty()
                || url.len() > 2_048
                || url.bytes().any(|byte| byte.is_ascii_control())
                || url.contains(['?', '#', '@'])
        })
        || !tasks.iter().any(|task| task.id == link.task_id)
        || links.iter().any(|candidate| {
            (candidate.task_id == link.task_id && candidate.provider == link.provider)
                || same_source_issue(candidate, &link)
                || (same_task_project(tasks, candidate, &link)
                    && (same_site_issue(candidate, &link) || same_site_key(candidate, &link)))
        })
    {
        return Err(StoreError::ConstraintViolation);
    }
    links.push(link);
    Ok(())
}

/// Only a pull-request link records a head commit, and only a full one.
pub(crate) fn head_oid_fits(link: &IssueLink) -> bool {
    link.head_oid.as_deref().is_none_or(|oid| {
        link.provider == IssueLinkProvider::PullRequest && termloop_domain::valid_commit_oid(oid)
    })
}

/// Jira issue uniqueness is per Project: separate Projects may each track the
/// same issue with their own Task.
pub(crate) fn same_task_project(
    tasks: &[termloop_domain::TaskRecord],
    existing: &IssueLink,
    incoming: &IssueLink,
) -> bool {
    let project_of = |task_id: &str| {
        tasks
            .iter()
            .find(|task| task.id == task_id)
            .map(|task| task.project_id.as_str())
    };
    match (project_of(&existing.task_id), project_of(&incoming.task_id)) {
        (Some(existing), Some(incoming)) => existing == incoming,
        // An orphaned link cannot be attributed; keep the conservative global rule.
        _ => true,
    }
}

pub(crate) fn same_source_issue(existing: &IssueLink, incoming: &IssueLink) -> bool {
    existing.provider == incoming.provider
        && existing.source_id.is_some()
        && existing.source_id == incoming.source_id
        && existing.external_id == incoming.external_id
        // A pull-request source follows whatever repository its Project's
        // remote names, so its numbers are only unique per repository.
        && (existing.provider == IssueLinkProvider::Jira || same_issue_scope(existing, incoming))
}

pub(crate) fn same_site_issue(existing: &IssueLink, incoming: &IssueLink) -> bool {
    existing.provider == incoming.provider
        && existing.external_id.is_some()
        && existing.external_id == incoming.external_id
        && same_issue_scope(existing, incoming)
}

pub(crate) fn same_site_key(existing: &IssueLink, incoming: &IssueLink) -> bool {
    existing.provider == incoming.provider
        && existing
            .external_ref
            .eq_ignore_ascii_case(&incoming.external_ref)
        && same_issue_scope(existing, incoming)
}

fn source_provider_for(provider: IssueLinkProvider) -> termloop_domain::TaskSourceProvider {
    match provider {
        IssueLinkProvider::Jira => termloop_domain::TaskSourceProvider::Jira,
        IssueLinkProvider::PullRequest => termloop_domain::TaskSourceProvider::GithubPullRequests,
    }
}

/// Jira numbers are unique per site; pull request numbers only per
/// repository, and every GitHub repository shares one host.
fn same_issue_scope(existing: &IssueLink, incoming: &IssueLink) -> bool {
    match existing.provider {
        IssueLinkProvider::Jira => {
            same_https_authority(existing.url.as_deref(), incoming.url.as_deref())
        }
        IssueLinkProvider::PullRequest => existing
            .url
            .as_deref()
            .and_then(termloop_domain::github_pull_request_repository)
            .zip(
                incoming
                    .url
                    .as_deref()
                    .and_then(termloop_domain::github_pull_request_repository),
            )
            .is_some_and(|(left, right)| left.eq_ignore_ascii_case(right)),
    }
}

fn same_https_authority(left: Option<&str>, right: Option<&str>) -> bool {
    left.and_then(https_authority)
        .zip(right.and_then(https_authority))
        .is_some_and(|(left, right)| left.eq_ignore_ascii_case(right))
}

fn https_authority(value: &str) -> Option<&str> {
    value.strip_prefix("https://")?.split('/').next()
}
