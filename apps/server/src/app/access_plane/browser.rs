//! Browser access to the access-plane listener.
//!
//! The listener stays loopback-only; a reverse proxy in front terminates
//! HTTPS. Two things let a browser use it, both off until an administrator
//! configures them:
//!
//! Only a Teams daemon has either; a Desktop daemon leaves the settings alone.
//!
//! - A web root. The listener then serves the Teams dashboard's fixed files
//!   at its own origin, so the page needs no CORS. Only `/` and the bundle's
//!   fixed file names are served, read through a confined directory handle
//!   that refuses links and non-regular files, with a strict
//!   Content-Security-Policy. The files are public: they hold no secrets.
//! - An origin allowlist. A request that carries an `Origin` header reaches a
//!   WebSocket or POST route only when that origin is listed, so a page from
//!   anywhere else cannot open a socket to the daemon from someone's browser.
//!   A request without `Origin` (native desktop, CLI, mobile, SSH tunnels)
//!   behaves exactly as before. Code-free `/enroll` refuses every origin
//!   regardless of this list.
//!
//! Browser settings live in their own private file, so `access-plane.json`
//! and older daemons reading it are untouched.

use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use termloop_contract::current::AccessBrowserAccessDto;

use super::super::AppState;
use super::ACCESS_FILE_LIMIT;

pub(super) const ACCESS_BROWSER_FILE: &str = "access-browser.json";
pub(super) const MAX_ALLOWED_ORIGINS: usize = 16;
const MAX_ORIGIN_BYTES: usize = 256;
const MAX_WEB_ROOT_BYTES: usize = 4096;
/// The largest dashboard file served. The bundle is well under this; a larger
/// file is refused rather than streamed.
const DASHBOARD_FILE_LIMIT: usize = 8 * 1024 * 1024;

/// The only names served, each with its fixed content type. `/` is the index.
pub(super) const DASHBOARD_FILES: [(&str, &str); 3] = [
    ("index.html", "text/html; charset=utf-8"),
    ("dashboard.js", "text/javascript; charset=utf-8"),
    ("dashboard.css", "text/css; charset=utf-8"),
];

/// The policy for every dashboard response. Scripts, styles and images come
/// only from this origin, network access only to it (the access-plane
/// WebSockets), nothing inline, no plugins, base rewrites or framing. The one
/// form target is GitHub: creating the server's GitHub App posts its manifest
/// there, and that form carries no secret.
pub(super) const DASHBOARD_CONTENT_SECURITY_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; base-uri 'none'; form-action https://github.com; frame-ancestors 'none'";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct BrowserAccessConfig {
    pub(super) version: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) web_root: Option<String>,
    #[serde(default)]
    pub(super) allowed_origins: Vec<String>,
}

impl BrowserAccessConfig {
    pub(super) fn empty() -> Self {
        Self {
            version: 1,
            web_root: None,
            allowed_origins: Vec::new(),
        }
    }

    /// What was set up under `path`, or nothing.
    pub(super) fn read(path: &Path) -> Result<Self, String> {
        let bytes = termloop_platform::read_bounded_file_if_present(path, ACCESS_FILE_LIMIT)
            .map_err(|error| format!("access browser configuration could not be read: {error}"))?;
        let Some(bytes) = bytes else {
            return Ok(Self::empty());
        };
        let browser = serde_json::from_slice::<Self>(&bytes)
            .map_err(|_| "access browser configuration is invalid".to_owned())?;
        browser.validate()?;
        Ok(browser)
    }

    pub(super) fn dto(&self) -> AccessBrowserAccessDto {
        AccessBrowserAccessDto {
            web_root: self.web_root.clone(),
            allowed_origins: self.allowed_origins.clone(),
        }
    }

    /// A stored configuration is used only when every value is one this
    /// daemon would itself have written.
    pub(super) fn validate(&self) -> Result<(), String> {
        let invalid = || "access browser configuration is unsupported".to_owned();
        if self.version != 1 || self.allowed_origins.len() > MAX_ALLOWED_ORIGINS {
            return Err(invalid());
        }
        if self
            .web_root
            .as_deref()
            .is_some_and(|root| validate_web_root_text(root).is_err())
        {
            return Err(invalid());
        }
        for origin in &self.allowed_origins {
            if normalize_origin(origin).as_deref() != Ok(origin.as_str()) {
                return Err(invalid());
            }
        }
        Ok(())
    }
}

/// The canonical form of one allowed origin: `scheme://host[:port]`, lower
/// case, without a default port, path, query, fragment or credentials.
/// HTTPS is required except for loopback hosts, where a developer may serve
/// plain HTTP through a local proxy.
pub(super) fn normalize_origin(value: &str) -> Result<String, String> {
    let invalid = || "origin is invalid: use https://host[:port]".to_owned();
    if value.is_empty() || value.len() > MAX_ORIGIN_BYTES {
        return Err(invalid());
    }
    let lower = value.to_ascii_lowercase();
    let (scheme, rest) = lower.split_once("://").ok_or_else(invalid)?;
    let default_port = match scheme {
        "https" => "443",
        "http" => "80",
        _ => return Err(invalid()),
    };
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (rest, None),
    };
    let host_valid = !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        });
    if !host_valid {
        return Err(invalid());
    }
    let port = match port {
        None => None,
        Some(port) => {
            if port.is_empty()
                || port.len() > 5
                || !port.bytes().all(|byte| byte.is_ascii_digit())
                || port.starts_with('0')
                || port.parse::<u32>().map_or(true, |port| port > 65_535)
            {
                return Err(invalid());
            }
            (port != default_port).then_some(port)
        }
    };
    let loopback = host == "localhost" || host == "127.0.0.1";
    if scheme == "http" && !loopback {
        return Err("origin must use https unless it is localhost or 127.0.0.1".to_owned());
    }
    Ok(match port {
        Some(port) => format!("{scheme}://{host}:{port}"),
        None => format!("{scheme}://{host}"),
    })
}

fn validate_web_root_text(value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > MAX_WEB_ROOT_BYTES
        || value.chars().any(char::is_control)
        || !Path::new(value).is_absolute()
    {
        return Err("web root must be an absolute directory path".to_owned());
    }
    Ok(())
}

/// A web root the administrator sets must be an absolute path to a real
/// directory the daemon can open now; a symbolic link is refused.
pub(super) fn validate_web_root(value: &str) -> Result<(), String> {
    validate_web_root_text(value)?;
    termloop_platform::WorkspaceFileReader::open(Path::new(value))
        .map(|_| ())
        .map_err(|_| "web root must be an existing directory and not a symbolic link".to_owned())
}

/// Whether a request may reach a WebSocket or POST route. Absent `Origin`
/// is a native client and is admitted as before; a present one must be
/// exactly one listed origin. `null`, repeated or non-text origins never are.
pub(super) fn request_origin_admitted(allowed: &[String], headers: &HeaderMap) -> bool {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    let Some(origin) = origins.next() else {
        return true;
    };
    if origins.next().is_some() {
        return false;
    }
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    let origin = origin.to_ascii_lowercase();
    allowed.contains(&origin)
}

/// Refuses a browser request from an origin that is not allowed before any
/// WebSocket upgrade or body read happens.
pub(super) async fn origin_guard(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    if !state.access_plane.origin_admitted(request.headers()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(request).await
}

pub(super) async fn dashboard_index(State(state): State<AppState>) -> Response {
    // Whoever opens the dashboard of a server that was started without Teams
    // learns that, instead of finding nothing.
    if state.access_plane.inner.dashboard_is_kept_off {
        return with_security_headers(
            (
                StatusCode::NOT_FOUND,
                format!("{}\n", termloop_core::CoreError::NeedsTeams),
            )
                .into_response(),
        );
    }
    dashboard_file(state, "index.html").await
}

pub(super) async fn dashboard_script(State(state): State<AppState>) -> Response {
    dashboard_file(state, "dashboard.js").await
}

pub(super) async fn dashboard_style(State(state): State<AppState>) -> Response {
    dashboard_file(state, "dashboard.css").await
}

async fn dashboard_file(state: AppState, name: &'static str) -> Response {
    let Some(root) = state.access_plane.web_root() else {
        // Unconfigured: exactly the 404 the listener gave before browser
        // access existed.
        return StatusCode::NOT_FOUND.into_response();
    };
    tokio::task::spawn_blocking(move || dashboard_response(&root, name))
        .await
        .unwrap_or_else(|_| with_security_headers(StatusCode::NOT_FOUND.into_response()))
}

/// Reads one fixed dashboard file from `root` and answers it with its fixed
/// content type and the dashboard's security headers. Any failure (missing,
/// a link, not a regular file, too large, unreadable) is the same 404, so the
/// response never describes the server's filesystem.
pub(super) fn dashboard_response(root: &Path, name: &str) -> Response {
    let Some((_, content_type)) = DASHBOARD_FILES.iter().find(|(file, _)| *file == name) else {
        return with_security_headers(StatusCode::NOT_FOUND.into_response());
    };
    let bytes = termloop_platform::WorkspaceFileReader::open(root)
        .and_then(|reader| reader.read_bytes(name, DASHBOARD_FILE_LIMIT));
    let Ok(bytes) = bytes else {
        return with_security_headers(StatusCode::NOT_FOUND.into_response());
    };
    let mut response = Response::new(Body::from(bytes));
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    with_security_headers(response)
}

fn with_security_headers(mut response: Response) -> Response {
    let headers = response.headers_mut();
    for (name, value) in [
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (
            header::CONTENT_SECURITY_POLICY,
            DASHBOARD_CONTENT_SECURITY_POLICY,
        ),
        (header::CACHE_CONTROL, "no-cache"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    headers.insert(
        "cross-origin-opener-policy",
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    response
}

pub(super) fn web_root_path(config: &BrowserAccessConfig) -> Option<PathBuf> {
    config.web_root.as_ref().map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "termloop-access-browser-{label}-{}-{}",
            std::process::id(),
            termloop_platform::generate_opaque_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn header_value<'a>(response: &'a Response, name: &str) -> Option<&'a str> {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
    }

    async fn body(response: Response) -> Vec<u8> {
        axum::body::to_bytes(response.into_body(), DASHBOARD_FILE_LIMIT)
            .await
            .unwrap()
            .to_vec()
    }

    fn assert_security_headers(response: &Response) {
        assert_eq!(
            header_value(response, "x-content-type-options"),
            Some("nosniff")
        );
        assert_eq!(
            header_value(response, "referrer-policy"),
            Some("no-referrer")
        );
        assert_eq!(header_value(response, "x-frame-options"), Some("DENY"));
        assert_eq!(
            header_value(response, "content-security-policy"),
            Some(DASHBOARD_CONTENT_SECURITY_POLICY)
        );
    }

    #[tokio::test]
    async fn fixed_dashboard_files_are_served_with_their_types_and_headers() {
        let root = temp_root("serve");
        std::fs::write(root.join("index.html"), "<!doctype html>").unwrap();
        std::fs::write(root.join("dashboard.js"), "export {};").unwrap();
        std::fs::write(root.join("dashboard.css"), "body{}").unwrap();
        for (name, content_type) in DASHBOARD_FILES {
            let response = dashboard_response(&root, name);
            assert_eq!(response.status(), StatusCode::OK, "{name}");
            assert_eq!(header_value(&response, "content-type"), Some(content_type));
            assert_security_headers(&response);
            assert!(!body(response).await.is_empty());
        }
        let policy = DASHBOARD_CONTENT_SECURITY_POLICY;
        assert!(policy.starts_with("default-src 'none';"));
        assert!(!policy.contains("unsafe-inline") && !policy.contains("unsafe-eval"));
        assert!(policy.contains("connect-src 'self'"));
        assert!(policy.contains("frame-ancestors 'none'"));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn other_names_traversal_and_missing_files_are_not_found() {
        let parent = temp_root("traversal");
        let root = parent.join("web");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(parent.join("secret.txt"), "secret").unwrap();
        std::fs::write(root.join("notes.txt"), "not part of the bundle").unwrap();
        for name in [
            "notes.txt",
            "../secret.txt",
            "..%2Fsecret.txt",
            "/etc/passwd",
            "",
            ".",
            "dashboard.js/../../secret.txt",
            // A listed name whose file is absent.
            "dashboard.js",
        ] {
            let response = dashboard_response(&root, name);
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{name}");
            assert_security_headers(&response);
        }
        std::fs::remove_dir_all(parent).ok();
    }

    // Symbolic links are refused by the platform's confined reader (see its
    // `retained_reader_rejects_links...` tests); tests/e2e/access-plane.mjs
    // covers a linked dashboard file and a linked web root end to end,
    // because OS conditionals and link creation belong to platform.

    #[test]
    fn oversized_and_non_regular_files_are_refused() {
        let root = temp_root("bounds");
        std::fs::write(
            root.join("dashboard.js"),
            vec![b'x'; DASHBOARD_FILE_LIMIT + 1],
        )
        .unwrap();
        std::fs::create_dir_all(root.join("dashboard.css")).unwrap();
        assert_eq!(
            dashboard_response(&root, "dashboard.js").status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            dashboard_response(&root, "dashboard.css").status(),
            StatusCode::NOT_FOUND
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn web_roots_must_be_absolute_existing_directories() {
        assert!(validate_web_root("relative/web").is_err());
        assert!(validate_web_root("").is_err());
        assert!(validate_web_root("/definitely/not/a/termloop/web/root").is_err());
        let root = temp_root("root");
        let file = root.join("file");
        std::fs::write(&file, "x").unwrap();
        assert!(validate_web_root(file.to_str().unwrap()).is_err());
        assert!(validate_web_root(root.to_str().unwrap()).is_ok());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn origins_normalise_to_one_canonical_form() {
        assert_eq!(
            normalize_origin("https://TermLoop.Example.com").as_deref(),
            Ok("https://termloop.example.com")
        );
        assert_eq!(
            normalize_origin("https://termloop.example.com:443").as_deref(),
            Ok("https://termloop.example.com")
        );
        assert_eq!(
            normalize_origin("https://box.tail1234.ts.net:8443").as_deref(),
            Ok("https://box.tail1234.ts.net:8443")
        );
        assert_eq!(
            normalize_origin("http://localhost:5173").as_deref(),
            Ok("http://localhost:5173")
        );
        for invalid in [
            "",
            "termloop.example.com",
            "http://termloop.example.com",
            "https://termloop.example.com/",
            "https://termloop.example.com/dashboard",
            "https://user@termloop.example.com",
            "https://termloop.example.com?x=1",
            "https://termloop.example.com:0",
            "https://termloop.example.com:65536",
            "https://-bad.example.com",
            "https://",
            "null",
            "ws://termloop.example.com",
            "file:///etc",
        ] {
            assert!(normalize_origin(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn only_listed_origins_are_admitted_and_absent_origin_is_unchanged() {
        let allowed = vec!["https://termloop.example.com".to_owned()];
        let mut headers = HeaderMap::new();
        assert!(request_origin_admitted(&allowed, &headers));
        assert!(request_origin_admitted(&[], &headers));
        headers.insert(
            header::ORIGIN,
            "https://termloop.example.com".parse().unwrap(),
        );
        assert!(request_origin_admitted(&allowed, &headers));
        assert!(!request_origin_admitted(&[], &headers));
        for refused in [
            "https://evil.example.com",
            "https://termloop.example.com.evil.com",
            "http://termloop.example.com",
            "null",
        ] {
            headers.insert(header::ORIGIN, refused.parse().unwrap());
            assert!(!request_origin_admitted(&allowed, &headers), "{refused}");
        }
        let mut repeated = HeaderMap::new();
        repeated.append(
            header::ORIGIN,
            "https://termloop.example.com".parse().unwrap(),
        );
        repeated.append(header::ORIGIN, "https://evil.example.com".parse().unwrap());
        assert!(!request_origin_admitted(&allowed, &repeated));
    }

    #[test]
    fn stored_configuration_must_be_canonical() {
        let mut config = BrowserAccessConfig::empty();
        assert!(config.validate().is_ok());
        assert_eq!(
            serde_json::to_value(&config).unwrap(),
            serde_json::json!({"version": 1, "allowedOrigins": []})
        );
        config.allowed_origins = vec!["https://TermLoop.example.com".into()];
        assert!(config.validate().is_err());
        config.allowed_origins = vec!["https://termloop.example.com".into()];
        assert!(config.validate().is_ok());
        config.web_root = Some("relative".into());
        assert!(config.validate().is_err());
        config.web_root = Some(std::env::temp_dir().to_str().unwrap().to_owned());
        assert!(config.validate().is_ok());
        config.allowed_origins = (0..=MAX_ALLOWED_ORIGINS)
            .map(|index| format!("https://host{index}.example.com"))
            .collect();
        assert!(config.validate().is_err());
    }
}
