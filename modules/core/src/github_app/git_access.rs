//! Who reads a github.com repository through Git: the App or the owner's
//! stored token where one of them acts, else the OS user's own Git
//! credential helpers.

use std::path::Path;
use std::time::Duration;

use termloop_gitio::{GitError, GitHubReadCredential, GitRunner};
use termloop_providers::{
    GITHUB_APP_REQUEST_TIMEOUT, GitHubAppConnection, GitHubAppFailure, GitHubRepository,
    parse_github_remote,
};

use super::GitHubTokenRefusal;
use crate::CoreError;

const REMOTE_READ_DEADLINE: Duration = Duration::from_millis(2_500);

/// The credential to read `repository` with; `None` leaves it to Git's own
/// helpers. Blocking: may ask GitHub. Never call under the core lock.
pub(crate) fn read_credential(
    github: Option<&GitHubAppConnection>,
    repository: &GitHubRepository,
) -> Result<Option<GitHubReadCredential>, GitHubAppFailure> {
    let Some(github) = github.filter(|github| github.may_act()) else {
        return Ok(None);
    };
    github
        .fetch_authorization(repository, GITHUB_APP_REQUEST_TIMEOUT)?
        .map(|authorization| {
            GitHubReadCredential::new(&repository.owner, &repository.name, authorization)
                .map_err(|_| GitHubAppFailure::Malformed)
        })
        .transpose()
}

/// `runner`, fetching what `remote` names with that credential.
pub(crate) fn runner_for_remote(
    github: Option<&GitHubAppConnection>,
    runner: &GitRunner,
    repository_path: &Path,
    remote: &[u8],
) -> Result<GitRunner, CoreError> {
    if !github.is_some_and(GitHubAppConnection::may_act) {
        return Ok(runner.clone());
    }
    let repository = runner
        .observe_remotes_with_timeout(repository_path, REMOTE_READ_DEADLINE)
        .map_err(|_| CoreError::RepositoryUnavailable)?
        .into_iter()
        .find(|found| found.name == remote)
        .and_then(|found| {
            found
                .fetch_urls
                .iter()
                .find_map(|url| parse_github_remote(url).ok())
        });
    let Some(repository) = repository else {
        return Ok(runner.clone());
    };
    read_credential(github, &repository)
        .map(|credential| runner.clone().with_read_credential(credential))
        .map_err(|failure| match failure {
            GitHubAppFailure::TokenRejected
            | GitHubAppFailure::TokenRefused
            | GitHubAppFailure::Refused
            | GitHubAppFailure::Unauthorized => access_refused(),
            _ => CoreError::RemoteUnavailable,
        })
}

/// A fetch with a credential that GitHub did not let in.
pub(crate) fn access_refused() -> CoreError {
    CoreError::GitHubTokenRefused(GitHubTokenRefusal::AccessRefused)
}

pub(crate) fn is_refused(runner: &GitRunner, error: &GitError) -> bool {
    runner.has_read_credential() && matches!(error, GitError::PermissionDenied { .. })
}
