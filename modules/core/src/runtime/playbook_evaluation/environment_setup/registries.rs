//! Which package registries the tracked branch names, beside those everybody
//! uses, and which of them kept its packages back. The files are untrusted:
//! only hosts, paths, and names of closed forms leave them.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use termloop_gitio::TreeFiles;
use termloop_providers::package_registry::{RegistryHost, RegistryKind};

use super::files::is_dotnet_file;

const REGISTRIES_MAX: usize = 16;
const FEEDS_MAX: usize = 100;
/// How many lines a tool puts between the address and the answer.
const LINES_APART: usize = 3;
const FILES_MAX: usize = 100_000;
const SETTINGS_MAX: usize = 50;
/// What a tool reads where the repository wants a password from the
/// environment. The relay replaces it.
const PLACEHOLDER: &str = "kept-by-termloop";

/// Registries that give their packages to everybody, and the places where
/// their packages say their code is. One counts only when the repository
/// itself states a password for it.
const PUBLIC: [&str; 34] = [
    "registry.npmjs.org",
    "registry.yarnpkg.com",
    "registry.npmmirror.com",
    "npm.jsr.io",
    "jsr.io",
    "api.nuget.org",
    "www.nuget.org",
    "nuget.org",
    "pypi.org",
    "pypi.python.org",
    "test.pypi.org",
    "files.pythonhosted.org",
    "download.pytorch.org",
    "repo.maven.apache.org",
    "repo1.maven.org",
    "central.sonatype.com",
    "oss.sonatype.org",
    "s01.oss.sonatype.org",
    "repository.apache.org",
    "repo.spring.io",
    "plugins.gradle.org",
    "services.gradle.org",
    "dl.google.com",
    "maven.google.com",
    "jitpack.io",
    "packagist.org",
    "repo.packagist.org",
    "rubygems.org",
    "index.rubygems.org",
    "index.crates.io",
    "static.crates.io",
    "crates.io",
    "proxy.golang.org",
    "sum.golang.org",
];
/// They give out code with Git, for which a relay that only reads is not
/// enough.
const FORGES: [&str; 6] = [
    "github.com",
    "api.github.com",
    "codeload.github.com",
    "gitlab.com",
    "bitbucket.org",
    "dev.azure.com",
];

/// One registry with what the tracked branch names of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NamedRegistry {
    pub(crate) host: RegistryHost,
    /// Of what names it first.
    pub(crate) kind: RegistryKind,
    pub(crate) feeds: BTreeSet<(RegistryKind, String)>,
    pub(crate) files: BTreeSet<(RegistryKind, String)>,
    /// The repository says that a password is needed.
    states_password: bool,
    /// Only the address of a module, which may be no registry at all.
    is_guess: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct NamedRegistries {
    pub(crate) registries: Vec<NamedRegistry>,
    /// Variables its tools want set, none of them with a password.
    pub(crate) settings: BTreeMap<String, String>,
}

/// Files that name registries and nothing else the setup looks at.
pub(super) fn wants(name: &str) -> bool {
    const NAMES: [&str; 10] = [
        ".npmrc",
        ".yarnrc",
        ".yarnrc.yml",
        "pnpm-workspace.yaml",
        "pip.conf",
        "composer.lock",
        "Gemfile.lock",
        // Of the folders `.cargo` and `.mvn`.
        "config.toml",
        "settings.xml",
        "init.gradle",
    ];
    NAMES.contains(&name) || name.eq_ignore_ascii_case("nuget.config")
}

pub(super) fn enters(name: &str) -> bool {
    matches!(name, ".cargo" | ".mvn")
}

/// Every `https://` address in `text`, as its host and its path.
fn addresses(text: &str) -> impl Iterator<Item = (RegistryHost, String)> + '_ {
    text.match_indices("https://")
        .filter_map(move |(at, start)| {
            let rest = &text[at + start.len()..];
            let end = rest
                .find(|c: char| {
                    c.is_whitespace() || c.is_control() || "\"'<>,;()[]{}|\\^`".contains(c)
                })
                .unwrap_or(rest.len());
            let address = &rest[..end];
            let end = address.find(['/', '?', '#']).unwrap_or(address.len());
            let (host, path) = address.split_at(end);
            // Whatever it says before the host is not ours to repeat.
            let host = RegistryHost::parse(host.rsplit('@').next()?)?;
            let path = path.split(['?', '#']).next().unwrap_or_default();
            let path = if path.is_empty() { "/" } else { path };
            (path.len() <= 2_048).then(|| (host, path.replace("&amp;", "&")))
        })
}

fn is_password_variable(name: &str) -> bool {
    const PARTS: [&str; 7] = ["TOKEN", "PASS", "SECRET", "AUTH", "PAT", "CRED", "KEY"];
    const NOT: [&str; 6] = ["PATH", "LD_", "DYLD_", "NODE_", "NPM_CONFIG_", "JAVA_"];
    (1..=80).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_uppercase())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
        && PARTS.iter().any(|part| name.contains(part))
        && !NOT.iter().any(|start| name.starts_with(start))
        && !name.ends_with("PATH")
}

/// The text between each `<name …>` and its end.
fn sections<'a>(text: &'a str, name: &str) -> Vec<&'a str> {
    let (open, close) = (format!("<{name}"), format!("</{name}>"));
    text.match_indices(&open)
        .filter_map(|(at, _)| {
            let rest = &text[at + open.len()..];
            let rest = rest.strip_prefix('>').or_else(|| {
                rest.starts_with(char::is_whitespace)
                    .then(|| rest.split_once('>').map(|(_, rest)| rest))
                    .flatten()
            })?;
            Some(&rest[..rest.find(&close)?])
        })
        .collect()
}

/// The name before the first `=` or `:` of a line.
fn key_of(line: &str) -> &str {
    line.split(['=', ':'])
        .next()
        .unwrap_or_default()
        .trim()
        .trim_matches(['"', '\''])
}

#[derive(Default)]
struct Found {
    registries: Vec<NamedRegistry>,
    settings: BTreeMap<String, String>,
}

impl Found {
    fn registry(&mut self, host: RegistryHost, kind: RegistryKind) -> Option<&mut NamedRegistry> {
        if FORGES.contains(&host.name()) {
            return None;
        }
        let at = match self.registries.iter().position(|known| known.host == host) {
            Some(at) => at,
            // Public ones are dropped only at the end.
            None if self.registries.len() < REGISTRIES_MAX + PUBLIC.len() => {
                self.registries.push(NamedRegistry {
                    host,
                    kind,
                    feeds: BTreeSet::new(),
                    files: BTreeSet::new(),
                    states_password: false,
                    is_guess: true,
                });
                self.registries.len() - 1
            }
            None => return None,
        };
        self.registries.get_mut(at)
    }

    fn feeds(&mut self, kind: RegistryKind, text: &str) {
        for (host, path) in addresses(text) {
            if let Some(registry) = self.registry(host, kind) {
                if registry.is_guess {
                    registry.kind = kind;
                    registry.is_guess = false;
                }
                if registry.feeds.len() < FEEDS_MAX {
                    registry.feeds.insert((kind, path));
                }
            }
        }
    }

    /// `is_file` tells packages from what else a lockfile links to.
    fn files(&mut self, kind: RegistryKind, text: &str, is_file: impl Fn(&str) -> bool) {
        for (host, path) in addresses(text).filter(|(_, path)| is_file(path)) {
            if PUBLIC.contains(&host.name()) {
                continue;
            }
            if let Some(registry) = self.registry(host, kind) {
                registry.is_guess = false;
                if registry.files.len() < FILES_MAX {
                    registry.files.insert((kind, path));
                }
            }
        }
    }

    fn states_password(&mut self, address: &str, kind: RegistryKind) {
        for (host, _) in addresses(address) {
            if let Some(registry) = self.registry(host, kind) {
                registry.states_password = true;
            }
        }
    }

    /// `${NAME}` without a value of its own.
    fn variables(&mut self, text: &str) {
        for (at, _) in text.match_indices("${") {
            let Some((name, _)) = text[at + 2..].split_once('}') else {
                continue;
            };
            if is_password_variable(name) {
                self.set(name.to_owned(), PLACEHOLDER);
            }
        }
    }

    fn set(&mut self, name: String, value: &str) {
        if self.settings.len() < SETTINGS_MAX {
            self.settings.insert(name, value.to_owned());
        }
    }

    fn read(&mut self, path: &str, text: &str) {
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        let folder = folder.rsplit('/').next().unwrap_or_default();
        let lines = |keep: &dyn Fn(&str) -> bool| {
            text.lines()
                .filter(|line| !line.trim_start().starts_with('#') && keep(line))
                .collect::<Vec<_>>()
                .join("\n")
        };
        match name {
            _ if name.eq_ignore_ascii_case("nuget.config") => {
                for sources in sections(text, "packageSources") {
                    self.feeds(RegistryKind::Nuget, sources);
                    if text.contains("<packageSourceCredentials>") {
                        self.states_password(sources, RegistryKind::Nuget);
                    }
                }
            }
            _ if is_dotnet_file(name) || name == "Directory.Build.props" => {
                for element in ["RestoreSources", "RestoreAdditionalProjectSources"] {
                    for sources in sections(text, element) {
                        self.feeds(RegistryKind::Nuget, sources);
                    }
                }
            }
            ".npmrc" => self.npmrc(text),
            ".yarnrc" => self.feeds(RegistryKind::Npm, &lines(&|line| line.contains("registry"))),
            ".yarnrc.yml" => {
                let servers = lines(&|line| line.contains("npmRegistryServer"));
                self.feeds(RegistryKind::Npm, &servers);
                if text.contains("npmAuth") || text.contains("npmAlwaysAuth: true") {
                    self.states_password(&servers, RegistryKind::Npm);
                }
                if text.contains("npmAlwaysAuth: true") {
                    self.set("YARN_NPM_AUTH_TOKEN".into(), PLACEHOLDER);
                }
                self.variables(text);
            }
            "pnpm-workspace.yaml" => {
                self.feeds(RegistryKind::Npm, &lines(&|line| !line.contains(".tgz")));
            }
            "package-lock.json" | "npm-shrinkwrap.json" | "yarn.lock" | "pnpm-lock.yaml" => {
                // Unless all of it is one line, which also links to people.
                let named = lines(&|line| {
                    line.len() < 10_000 && (line.contains("resolved") || line.contains("tarball:"))
                });
                self.files(RegistryKind::Npm, &named, |_| true);
                self.files(RegistryKind::Npm, text, |path| {
                    path.contains("/-/") || path.ends_with(".tgz")
                });
            }
            "pom.xml" | "settings.xml" => {
                for part in ["repositories", "pluginRepositories", "mirrors"] {
                    for part in sections(text, part) {
                        for address in sections(part, "url") {
                            self.feeds(RegistryKind::Maven, address);
                        }
                    }
                }
            }
            "build.gradle"
            | "build.gradle.kts"
            | "settings.gradle"
            | "settings.gradle.kts"
            | "init.gradle" => {
                let named = lines(&|line| line.contains("url") || line.contains("maven("));
                self.feeds(RegistryKind::Maven, &named);
            }
            "requirements.txt" | "pip.conf" => {
                let named = lines(&|line| {
                    line.contains("index-url")
                        || line.contains("find-links")
                        || line.trim_start().starts_with("-i ")
                });
                self.feeds(RegistryKind::Pip, &named);
            }
            "pyproject.toml" | "Pipfile" | "poetry.lock" => {
                let named = lines(&|line| {
                    let key = key_of(line);
                    key == "url" && !line.contains(".whl") && !line.contains(".tar.gz")
                        || key.ends_with("index-url")
                });
                self.feeds(RegistryKind::Pip, &named);
            }
            "uv.lock" => {
                for (_, after) in text
                    .match_indices("registry = \"")
                    .map(|(at, m)| text.split_at(at + m.len()))
                {
                    self.feeds(
                        RegistryKind::Pip,
                        after.split('"').next().unwrap_or_default(),
                    );
                }
                self.files(RegistryKind::Pip, text, |path| {
                    path.ends_with(".whl") || path.ends_with(".tar.gz") || path.ends_with(".zip")
                });
            }
            "composer.json" => self.composer(text),
            "composer.lock" => self.files(RegistryKind::Composer, text, |path| {
                [".zip", ".tar", ".tgz", ".tar.gz"]
                    .iter()
                    .any(|end| path.ends_with(end))
            }),
            "Gemfile" => {
                let named = lines(&|line| line.trim_start().starts_with("source"));
                self.feeds(RegistryKind::Rubygems, &named);
            }
            "Gemfile.lock" => {
                let named = lines(&|line| {
                    line.trim_start().starts_with("remote:") && !line.trim_end().ends_with(".git")
                });
                self.feeds(RegistryKind::Rubygems, &named);
            }
            "config.toml" if folder == ".cargo" => self.cargo(text),
            "Cargo.lock" => {
                let named = lines(&|line| line.contains("\"sparse+https://"));
                self.feeds(RegistryKind::Cargo, &named);
            }
            "go.mod" => self.modules(text),
            _ => {}
        }
    }

    fn npmrc(&mut self, text: &str) {
        for line in text.lines().map(str::trim) {
            if line.starts_with(['#', ';']) {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            if key == "registry" || key.ends_with(":registry") {
                self.feeds(RegistryKind::Npm, value);
            } else if key.starts_with("//")
                && [":_auth", ":_password", ":username"]
                    .iter()
                    .any(|name| key.contains(name))
            {
                let address = key.rsplit_once(':').map_or(key, |(address, _)| address);
                self.states_password(&format!("https:{address}"), RegistryKind::Npm);
            }
        }
        self.variables(text);
    }

    fn composer(&mut self, text: &str) {
        let said = serde_json::from_str::<Value>(text).unwrap_or_default();
        let repositories = match &said["repositories"] {
            Value::Array(all) => all.iter().collect::<Vec<_>>(),
            Value::Object(all) => all.values().collect(),
            _ => return,
        };
        for repository in repositories {
            if repository["type"] == "composer"
                && let Some(address) = repository["url"].as_str()
            {
                self.feeds(RegistryKind::Composer, address);
            }
        }
    }

    fn cargo(&mut self, text: &str) {
        let mut registry = None;
        for line in text.lines().map(str::trim) {
            if let Some(section) = line.strip_prefix('[') {
                registry = section
                    .split(']')
                    .next()
                    .and_then(|section| section.strip_prefix("registries."))
                    .map(|name| name.trim_matches('"').to_owned());
            } else if matches!(key_of(line), "index" | "registry")
                && line.contains("\"sparse+https://")
            {
                self.feeds(RegistryKind::Cargo, line);
                // Without one Cargo does not even ask.
                if let Some(name) = registry.as_ref().filter(|name| {
                    (1..=64).contains(&name.len())
                        && name
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
                }) {
                    let name = name.to_ascii_uppercase().replace('-', "_");
                    self.set(format!("CARGO_REGISTRIES_{name}_TOKEN"), PLACEHOLDER);
                }
            }
        }
    }

    /// Go asks the host in a module's own name where the module is.
    fn modules(&mut self, text: &str) {
        for line in text.lines().map(str::trim) {
            let module = line.strip_prefix("require ").unwrap_or(line);
            let mut words = module.split_ascii_whitespace();
            let (Some(module), Some(version)) = (words.next(), words.next()) else {
                continue;
            };
            let (host, path) = module.split_once('/').unwrap_or((module, ""));
            if !version.starts_with('v') || !host.contains('.') || host.contains(':') {
                continue;
            }
            if let Some(host) = RegistryHost::parse(host)
                && let Some(registry) = self.registry(host, RegistryKind::Go)
                && registry.feeds.len() < FEEDS_MAX
            {
                registry
                    .feeds
                    .insert((RegistryKind::Go, format!("/{path}")));
            }
        }
    }
}

impl NamedRegistries {
    pub(crate) fn of(files: &TreeFiles) -> Self {
        let mut found = Found::default();
        for (path, content) in &files.files {
            if let Some(text) = content
                .as_deref()
                .and_then(|content| std::str::from_utf8(content).ok())
            {
                found.read(path, text);
            }
        }
        let mut registries = found.registries;
        for registry in &mut registries {
            // A password for a host that nothing else names is for its root.
            if registry.feeds.is_empty() && registry.files.is_empty() {
                registry.feeds.insert((registry.kind, "/".into()));
            }
            registry.is_guess &= !registry.states_password;
        }
        registries
            .retain(|registry| registry.states_password || !PUBLIC.contains(&registry.host.name()));
        // Those that are certain first; one of the others is rarely needed.
        registries.sort_by_key(|registry| registry.is_guess);
        registries.truncate(REGISTRIES_MAX);
        Self {
            settings: if registries.is_empty() {
                BTreeMap::new()
            } else {
                found.settings
            },
            registries,
        }
    }

    pub(crate) fn names(&self, host: &RegistryHost) -> bool {
        self.registries
            .iter()
            .any(|registry| registry.host == *host)
    }

    pub(crate) fn certain(&self) -> impl Iterator<Item = &NamedRegistry> {
        self.registries.iter().filter(|registry| !registry.is_guess)
    }

    /// Adds what is named here to what decides about an environment. A
    /// repository that names nothing keeps its earlier fingerprint.
    pub(super) fn decides(&self, mut facts: Value) -> Value {
        let feeds = self
            .certain()
            .map(|registry| (registry.host.to_string(), &registry.feeds))
            .collect::<Vec<_>>();
        if let Some(facts) = facts.as_array_mut().filter(|_| !feeds.is_empty()) {
            facts.push(serde_json::json!(feeds));
        }
        facts
    }

    /// The registry that kept its packages back, by what a failed download
    /// printed. `asks` says of which one it can be: not of one whose password
    /// is there.
    pub(crate) fn refused_by(
        &self,
        output: &str,
        asks: impl Fn(&NamedRegistry) -> bool,
    ) -> Option<&NamedRegistry> {
        let output = output.to_ascii_lowercase();
        let lines = output.lines().collect::<Vec<_>>();
        let possible = self
            .registries
            .iter()
            .filter(|registry| asks(registry))
            .collect::<Vec<_>>();
        // The answer is mostly in the line of its address, else near it.
        let refusals = (0..lines.len())
            .filter(|at| is_refusal(lines[*at]))
            .collect::<Vec<_>>();
        let around = |at: usize| {
            (0..=LINES_APART)
                .flat_map(move |apart| [at.checked_sub(apart), Some(at + apart)])
                .flatten()
                .filter_map(|at| lines.get(at))
        };
        let named = refusals.iter().find_map(|at| {
            // One that names an address is about that one alone.
            let own = lines[*at].contains("://").then_some(&lines[*at]);
            let near = own.is_none().then(|| around(*at));
            own.into_iter()
                .chain(near.into_iter().flatten())
                .find_map(|line| {
                    possible
                        .iter()
                        .find(|registry| names_host(line, &registry.host))
                })
        });
        // Some hide a package they give to nobody unknown.
        let hidden = || {
            possible.iter().find(|registry| {
                registry.states_password
                    && lines
                        .iter()
                        .any(|line| names_host(line, &registry.host) && has_number(line, "404"))
            })
        };
        if let Some(registry) = named.or_else(hidden) {
            return Some(registry);
        }
        // Some say only that somebody refused, and nobody else is named.
        let is_nameless = refusals
            .iter()
            .any(|at| !around(*at).any(|line| line.contains("://")));
        if !is_nameless {
            return None;
        }
        possible
            .iter()
            .filter(|registry| !registry.is_guess)
            .max_by_key(|registry| {
                (
                    output.contains(registry.host.name()),
                    registry.states_password,
                )
            })
            .copied()
    }
}

/// The host itself, not one that only begins or ends like it.
fn names_host(line: &str, host: &RegistryHost) -> bool {
    let is_part = |byte: Option<&u8>| {
        byte.is_some_and(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(byte))
    };
    line.match_indices(host.name()).any(|(at, name)| {
        let bytes = line.as_bytes();
        !is_part(at.checked_sub(1).and_then(|before| bytes.get(before)))
            && match bytes.get(at + name.len()..).unwrap_or_default() {
                // The end of a sentence.
                [b'.', rest @ ..] => !rest.first().is_some_and(u8::is_ascii_alphanumeric),
                rest => !is_part(rest.first()),
            }
    })
}

/// `number` as a word of its own, or after a tool's own letters as in `E401`.
fn has_number(line: &str, number: &str) -> bool {
    line.match_indices(number).any(|(at, _)| {
        let before = line[..at].chars().next_back();
        let after = line[at + number.len()..].chars().next();
        !before.is_some_and(|c| c.is_ascii_digit() || matches!(c, '.' | '-'))
            && !after.is_some_and(|c| c.is_ascii_alphanumeric() || c == '.')
    })
}

/// Whether a line, in small letters, says that a password is missing.
fn is_refusal(line: &str) -> bool {
    const SAID: [&str; 11] = [
        "unauthorized",
        "authentication is required",
        "authentication required",
        "required authentication",
        "requires authentication",
        "no authentication configured",
        "invalid authentication",
        "unable to authenticate",
        "credentials not correct",
        "bad username or password",
        "no token found",
    ];
    // The proxy says 403 of an address that is not public, too.
    const ABOUT_NUMBERS: [&str; 8] = [
        "response",
        "code",
        "http",
        "status",
        "forbidden",
        "e40",
        "fetch_40",
        "got 40",
    ];
    SAID.iter().any(|said| line.contains(said))
        || (["401", "403"].iter().any(|number| has_number(line, number))
            && ABOUT_NUMBERS.iter().any(|word| line.contains(word)))
}

#[cfg(test)]
mod tests;
