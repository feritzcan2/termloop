//! Registries that hand nothing to the server. This is the one place that
//! tells one from other failures: after a command that fetches failed, or when
//! a setup agent says so.

use termloop_domain::{EnvironmentAskKind, EnvironmentSetupFailure as Failure};

/// Public ones, which ask nobody for a password. A 403 of theirs is a limit
/// or a mistake.
const PUBLIC: [&str; 22] = [
    "alpinelinux.org",
    "api.github.com",
    "codeload.github.com",
    "crates.io",
    "debian.org",
    "docker.io",
    "github.com",
    "golang.org",
    "gradle.org",
    "maven.apache.org",
    "maven.org",
    "nodejs.org",
    "npmjs.org",
    "nuget.org",
    "packagist.org",
    "pypi.org",
    "python.org",
    "pythonhosted.org",
    "rubygems.org",
    "rust-lang.org",
    "ubuntu.com",
    "yarnpkg.com",
];
/// How many lines a tool puts between the address and the answer.
const LINES_APART: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RefusedRegistry {
    pub(crate) host: String,
    pub(crate) kind: EnvironmentAskKind,
    /// What a setup agent said of it. Untrusted.
    pub(crate) why: Option<String>,
}

/// The registry behind a failure, when its command printed that one refused
/// it. A failed build does not count: a test may print the same.
pub(super) fn behind(failure: Failure, output: Option<&str>) -> Option<RefusedRegistry> {
    matches!(
        failure,
        Failure::ImageFailed | Failure::CacheFailed | Failure::InstallFailed
    )
    .then(|| refused(output?))
    .flatten()
}

fn refused(output: &str) -> Option<RefusedRegistry> {
    let lines = output.lines().collect::<Vec<_>>();
    lines.iter().enumerate().find_map(|(at, line)| {
        let kind = refusal(line)?;
        // The answer is mostly in the line of its address, else near it.
        let near = (0..=LINES_APART).flat_map(|apart| [at.checked_sub(apart), Some(at + apart)]);
        let host = near
            .flatten()
            .filter_map(|index| lines.get(index))
            .find_map(|line| host_in(line))?;
        Some(RefusedRegistry {
            host,
            kind,
            why: None,
        })
    })
}

fn refusal(line: &str) -> Option<EnvironmentAskKind> {
    let line = line.to_ascii_lowercase();
    let says = |code: &str| {
        line.match_indices(code).any(|(at, _)| {
            let is_digit = |byte: Option<&u8>| byte.is_some_and(u8::is_ascii_digit);
            let bytes = line.as_bytes();
            !is_digit(at.checked_sub(1).and_then(|before| bytes.get(before)))
                && !is_digit(bytes.get(at + code.len()))
        })
    };
    // A number alone may count packages.
    let is_answer = ["error", "status", "code", "http ", "response", "got "]
        .iter()
        .any(|said| line.contains(said));
    let is_refused = (is_answer && (says("401") || says("403")))
        || ["unauthorized", "forbidden", "authentication required"]
            .iter()
            .any(|said| line.contains(said));
    // The proxy itself answers a tunnel to an address that is not public.
    is_refused.then(|| {
        if line.contains("tunnel") {
            EnvironmentAskKind::PrivateRegistry
        } else {
            EnvironmentAskKind::Credential
        }
    })
}

/// The host of the first address in it that may belong to a company.
fn host_in(line: &str) -> Option<String> {
    line.split("://").skip(1).find_map(|rest| {
        let host = rest
            .split(|end: char| end.is_whitespace() || "/?#\"'`)>,;".contains(end))
            .next()?;
        let host = host.rsplit('@').next()?.split(':').next()?;
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        let is_public = PUBLIC
            .iter()
            .any(|public| host == *public || is_below(&host, public));
        (!is_public && valid_host(&host)).then_some(host)
    })
}

fn is_below(host: &str, domain: &str) -> bool {
    // Hosts of companies are below this one.
    domain != "github.com"
        && host
            .strip_suffix(domain)
            .is_some_and(|start| start.ends_with('.'))
}

pub(super) fn valid_host(host: &str) -> bool {
    host.len() <= 253
        && host.contains('.')
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_registry_that_wants_a_password_is_told_from_other_failures() {
        use EnvironmentAskKind::{Credential, PrivateRegistry};
        for (output, host, kind) in [
            (
                "a.csproj : error NU1301: Unable to load the service index for source https://pkgs.acme.example/_packaging/main/nuget/v3/index.json.\n\
                 a.csproj : error NU1301:   Response status code does not indicate success: 401 (Unauthorized).",
                "pkgs.acme.example",
                Credential,
            ),
            (
                "npm error code E401\nnpm error 401 Unauthorized - GET https://npm.acme.example/@acme%2fui - authentication token not provided",
                "npm.acme.example",
                Credential,
            ),
            (
                "Could not transfer artifact com.acme:core:pom:1.2 from/to acme (https://maven.acme.example:8443/releases): status code: 403, reason phrase: Forbidden (403)",
                "maven.acme.example",
                Credential,
            ),
            (
                "ERROR: HTTP error 401 while getting https://pypi.acme.example/simple/core/",
                "pypi.acme.example",
                Credential,
            ),
            (
                "error: failed to get `core` as a dependency\n  failed to query https://crates.acme.example/index/config.json\n  got 401",
                "crates.acme.example",
                Credential,
            ),
            (
                "Authentication required by \"https://gems.acme.example/\" (Gem::...)",
                "gems.acme.example",
                Credential,
            ),
            (
                "curl: (56) CONNECT tunnel failed, response 403 for https://nexus.acme.example/repository",
                "nexus.acme.example",
                PrivateRegistry,
            ),
            (
                "npm error 401 Unauthorized - GET https://npm.pkg.github.com/@acme%2fui",
                "npm.pkg.github.com",
                Credential,
            ),
        ] {
            let found = behind(Failure::CacheFailed, Some(output));
            let expected = RefusedRegistry {
                host: host.into(),
                kind,
                why: None,
            };
            assert_eq!(found, Some(expected), "{output}");
            assert_eq!(behind(Failure::BuildFailed, Some(output)), None);
        }
        for other in [
            "npm error 404 Not Found - GET https://npm.acme.example/left-pad",
            "npm error 403 Forbidden - GET https://registry.npmjs.org/left-pad",
            "added 401 packages\nfetch https://npm.acme.example/ took 14013 ms",
            "403 Forbidden",
            "error 401 at http://termloop-proxy:3128",
        ] {
            assert_eq!(behind(Failure::CacheFailed, Some(other)), None, "{other}");
        }
    }
}
