//! GitHub's App manifest flow: what the browser posts to create the server's
//! App, and the exchange of the code GitHub hands back for the App itself.

use std::time::Duration;

use serde::Deserialize;
use serde_json::json;
use termloop_platform::SecureSecret;
use zeroize::Zeroize;

use super::{
    GitHubAppApiMethod, GitHubAppApiRequest, GitHubAppConnection, GitHubAppFailure,
    GitHubAppIdentity, GitHubAppRegistration, transport_failure,
};

const DEFAULT_NAME: &str = "TermLoop Teams";
/// GitHub's own limit.
const NAME_MAX_CHARS: usize = 34;
/// The exchange happens once, so it may wait longer than other requests.
const CONVERSION_TIMEOUT: Duration = Duration::from_secs(9);
const RETURN_URL_MAX_BYTES: usize = 300;
const ORGANIZATION_MAX_BYTES: usize = 39;
const CODE_MAX_BYTES: usize = 256;
/// GitHub wants a webhook address even for an App whose webhook is off, and
/// refuses one on a loopback host. Nothing is ever sent to it.
const INACTIVE_WEBHOOK_URL: &str = "https://example.com/termloop-teams-webhook-is-off";

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum GitHubAppManifestError {
    #[error("returnUrl: must be this dashboard's own https address, or http on this computer")]
    ReturnUrl,
    #[error(
        "organization: enter a GitHub organization's login: letters, digits and single hyphens"
    )]
    Organization,
    #[error("name: enter 1 to 34 characters")]
    Name,
}

/// A manifest whose every variable part was validated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubAppManifest {
    return_url: String,
    organization: Option<String>,
    name: String,
}

impl GitHubAppManifest {
    pub fn new(
        return_url: &str,
        organization: Option<&str>,
        name: Option<&str>,
    ) -> Result<Self, GitHubAppManifestError> {
        let name = name.unwrap_or(DEFAULT_NAME).trim();
        if name.is_empty()
            || name.chars().count() > NAME_MAX_CHARS
            || name.chars().any(char::is_control)
        {
            return Err(GitHubAppManifestError::Name);
        }
        if organization.is_some_and(|login| !valid_organization(login)) {
            return Err(GitHubAppManifestError::Organization);
        }
        Ok(Self {
            return_url: own_origin(return_url).ok_or(GitHubAppManifestError::ReturnUrl)?,
            organization: organization.map(str::to_owned),
            name: name.to_owned(),
        })
    }

    /// The github.com page the browser posts the manifest to.
    pub fn post_url(&self) -> String {
        match &self.organization {
            Some(login) => format!("https://github.com/organizations/{login}/settings/apps/new"),
            None => "https://github.com/settings/apps/new".into(),
        }
    }

    pub fn to_json(&self) -> String {
        json!({
            "name": self.name,
            "url": self.return_url,
            "redirect_url": self.return_url,
            "public": false,
            "hook_attributes": { "url": INACTIVE_WEBHOOK_URL, "active": false },
            "default_permissions": {
                "pull_requests": "write",
                "statuses": "write",
                "checks": "read",
                "actions": "read",
                // Fixes are pushed with it; every other use asks for a token
                // that may only read.
                "contents": "write",
                "metadata": "read",
            },
            "default_events": [],
        })
        .to_string()
    }
}

fn valid_organization(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= ORGANIZATION_MAX_BYTES
        && !login.starts_with('-')
        && !login.ends_with('-')
        && !login.contains("--")
        && login
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// `value` as `scheme://host[:port]/` when it is an https origin, or an http
/// one on a loopback host. The dashboard is always served at the root.
fn own_origin(value: &str) -> Option<String> {
    if value.len() > RETURN_URL_MAX_BYTES
        || !value.bytes().all(|byte| byte.is_ascii_graphic())
        || value.contains(['@', '\\', '?', '#'])
    {
        return None;
    }
    let url = reqwest::Url::parse(value).ok()?;
    let host = url.host_str()?;
    let allowed = match url.scheme() {
        "https" => true,
        "http" => matches!(host, "localhost" | "127.0.0.1" | "[::1]"),
        _ => false,
    };
    (allowed && url.path() == "/" && url.username().is_empty() && url.password().is_none())
        .then(|| url.to_string())
}

/// GitHub's answer to the exchange. Its `client_secret` is not kept: it only
/// serves sign-in on behalf of users, which TermLoop does not do.
#[derive(Deserialize)]
struct Conversion {
    id: u64,
    slug: String,
    name: String,
    owner: ConversionOwner,
    html_url: String,
    #[serde(default)]
    client_id: Option<String>,
    pem: String,
    #[serde(default)]
    webhook_secret: Option<String>,
}

#[derive(Deserialize)]
struct ConversionOwner {
    login: String,
}

impl Drop for Conversion {
    fn drop(&mut self) {
        self.pem.zeroize();
        self.webhook_secret.zeroize();
    }
}

impl GitHubAppConnection {
    /// Exchanges the one-time `code` for the App it stands for. GitHub asks
    /// for no authentication: the code itself is the proof. `Refused` for a
    /// code GitHub does not (or no longer) know. Blocking.
    pub fn convert_manifest(&self, code: &str) -> Result<GitHubAppRegistration, GitHubAppFailure> {
        if code.is_empty()
            || code.len() > CODE_MAX_BYTES
            || !code
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err(GitHubAppFailure::Refused);
        }
        let response = self
            .api
            .send(
                &GitHubAppApiRequest {
                    method: GitHubAppApiMethod::Post,
                    path: format!("/app-manifests/{code}/conversions"),
                    bearer: None,
                    body: None,
                },
                CONVERSION_TIMEOUT,
            )
            .map_err(transport_failure)?;
        if response.rate_limited {
            return Err(GitHubAppFailure::RateLimited);
        }
        match response.status {
            201 => {}
            404 | 422 => return Err(GitHubAppFailure::Refused),
            _ => return Err(GitHubAppFailure::Failed),
        }
        let mut answer: Conversion =
            serde_json::from_slice(&response.body).map_err(|_| GitHubAppFailure::Malformed)?;
        let secret = |value: String| SecureSecret::new(value.into_bytes());
        let private_key =
            secret(std::mem::take(&mut answer.pem)).ok_or(GitHubAppFailure::Malformed)?;
        let webhook_secret = answer.webhook_secret.take().and_then(secret);
        GitHubAppRegistration::new(
            GitHubAppIdentity {
                app_id: answer.id,
                slug: std::mem::take(&mut answer.slug),
                name: std::mem::take(&mut answer.name),
                owner_login: std::mem::take(&mut answer.owner.login),
                html_url: std::mem::take(&mut answer.html_url),
                client_id: answer.client_id.take(),
            },
            private_key,
            webhook_secret,
        )
        .ok_or(GitHubAppFailure::Malformed)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::test_support::{FakeGitHubAppApi, answer, test_app_key};
    use super::*;

    #[test]
    fn the_return_url_is_the_dashboards_own_origin_and_nothing_else() {
        for (given, kept) in [
            ("https://teams.acme.example", "https://teams.acme.example/"),
            (
                "https://teams.acme.example:8443/",
                "https://teams.acme.example:8443/",
            ),
            ("http://127.0.0.1:4400/", "http://127.0.0.1:4400/"),
            ("http://localhost:4400", "http://localhost:4400/"),
            ("http://[::1]:4400/", "http://[::1]:4400/"),
        ] {
            assert_eq!(own_origin(given).as_deref(), Some(kept));
        }
        for bad in [
            "",
            "teams.acme.example",
            "http://teams.acme.example/",
            "http://127.0.0.1.evil.example/",
            "http://localhost.evil.example/",
            "https://user:pass@teams.acme.example/",
            "https://@teams.acme.example/",
            "https://teams.acme.example/#x",
            "https://teams.acme.example/?x=1",
            "https://teams.acme.example/elsewhere",
            "https:\\\\teams.acme.example",
            "https://teams.acme.example/ ",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "https://",
            &format!("https://{}.example/", "a".repeat(300)),
        ] {
            assert_eq!(own_origin(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_manifest_asks_for_exactly_the_needed_permissions_and_no_events() {
        let manifest =
            GitHubAppManifest::new("https://teams.acme.example", Some("acme-corp"), None).unwrap();
        assert_eq!(
            manifest.post_url(),
            "https://github.com/organizations/acme-corp/settings/apps/new"
        );
        let json: Value = serde_json::from_str(&manifest.to_json()).unwrap();
        assert_eq!(json["name"], "TermLoop Teams");
        assert_eq!(json["public"], false);
        assert_eq!(json["hook_attributes"]["active"], false);
        assert_eq!(json["redirect_url"], "https://teams.acme.example/");
        assert_eq!(json["default_events"], json!([]));
        assert_eq!(
            json["default_permissions"],
            json!({
                "pull_requests": "write", "statuses": "write", "checks": "read",
                "actions": "read", "contents": "write", "metadata": "read",
            })
        );
        let own = GitHubAppManifest::new("http://localhost:1/", None, Some(" Acme CI ")).unwrap();
        assert_eq!(own.post_url(), "https://github.com/settings/apps/new");
        assert_eq!(own.name, "Acme CI");
    }

    #[test]
    fn organizations_and_names_are_validated() {
        let long = "a".repeat(40);
        for bad in [
            "",
            "-acme",
            "acme-",
            "ac--me",
            "ac/me",
            "../settings",
            "acme?x",
            "é",
            " acme",
            &long,
        ] {
            assert_eq!(
                GitHubAppManifest::new("https://a.example", Some(bad), None),
                Err(GitHubAppManifestError::Organization),
                "{bad:?}"
            );
        }
        for bad in ["", "  ", "a\nb", &"x".repeat(35)] {
            assert_eq!(
                GitHubAppManifest::new("https://a.example", None, Some(bad)),
                Err(GitHubAppManifestError::Name),
                "{bad:?}"
            );
        }
    }

    fn conversion() -> Value {
        json!({
            "id": 4242, "slug": "termloop-teams-acme", "name": "TermLoop Teams Acme",
            "owner": { "login": "acme" }, "html_url": "https://github.com/apps/termloop-teams-acme",
            "client_id": "Iv23x", "client_secret": "client-secret-value",
            "webhook_secret": null, "pem": test_app_key().pem,
        })
    }

    #[test]
    fn the_code_is_exchanged_once_without_authentication() {
        let api = FakeGitHubAppApi::new(|_| answer(201, conversion()));
        let app = GitHubAppConnection::with_api(api.clone())
            .convert_manifest("one-time_code1")
            .unwrap();
        assert_eq!(app.identity().app_id, 4242);
        assert_eq!(app.identity().owner_login, "acme");
        let stored = app.to_private_document().unwrap();
        assert!(!String::from_utf8_lossy(&stored).contains("client-secret-value"));
        let seen = api.seen();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].path, "/app-manifests/one-time_code1/conversions");
        assert_eq!(seen[0].bearer, None);
    }

    #[test]
    fn a_code_that_is_no_code_is_never_sent_and_failures_name_nothing() {
        let api = FakeGitHubAppApi::new(|_| answer(404, json!({ "message": "Not Found" })));
        let app = GitHubAppConnection::with_api(api.clone());
        for bad in ["", "a/b", "../../user", "a?b", "a b", &"a".repeat(257)] {
            assert_eq!(
                app.convert_manifest(bad).map(|_| ()),
                Err(GitHubAppFailure::Refused)
            );
        }
        assert!(api.seen().is_empty());
        let failure = app.convert_manifest("secretcode").map(|_| ()).unwrap_err();
        assert_eq!(failure, GitHubAppFailure::Refused);
        assert!(!format!("{failure} {failure:?}").contains("secretcode"));

        let mut broken = conversion();
        broken["pem"] = json!("not a key");
        let app = GitHubAppConnection::with_api(FakeGitHubAppApi::new(move |_| {
            answer(201, broken.clone())
        }));
        assert_eq!(
            app.convert_manifest("code").map(|_| ()),
            Err(GitHubAppFailure::Malformed)
        );
    }
}
