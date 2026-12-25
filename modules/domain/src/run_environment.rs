//! A Project's run environment: how the commands of an agent with the `run`
//! permission are executed. Everything here is admin configuration; nothing
//! in it comes from a repository or a pull request.

use serde::{Deserialize, Serialize};

use crate::{
    FIXER_ATTEMPTS_DEFAULT, FIXER_ATTEMPTS_LIMIT, PROTECTED_PATH_PATTERN_MAX_BYTES,
    PROTECTED_PATHS_DEFAULT, PROTECTED_PATHS_MAX, valid_protected_path_pattern,
    valid_tracked_branch_name,
};

pub const RUN_IMAGE_MAX_BYTES: usize = 255;
pub const RUN_MEMORY_MIN_MB: u32 = 256;
pub const RUN_MEMORY_MAX_MB: u32 = 65_536;
pub const RUN_MEMORY_DEFAULT_MB: u32 = 4_096;
pub const RUN_CPUS_MIN: u32 = 1;
pub const RUN_CPUS_MAX: u32 = 32;
pub const RUN_CPUS_DEFAULT: u32 = 2;
pub const RUN_COMMAND_TIMEOUT_MIN_SECONDS: u32 = 10;
pub const RUN_COMMAND_TIMEOUT_MAX_SECONDS: u32 = 3_600;
pub const RUN_COMMAND_TIMEOUT_DEFAULT_SECONDS: u32 = 600;
pub const RUN_TOTAL_MIN_SECONDS: u32 = 300;
pub const RUN_TOTAL_MAX_SECONDS: u32 = 7_200;
pub const RUN_TOTAL_DEFAULT_SECONDS: u32 = 1_800;
/// What `/workspace` and the home directory of one run may hold together when
/// they are on disk.
pub const RUN_DISK_MIN_MB: u32 = 1_024;
pub const RUN_DISK_MAX_MB: u32 = 524_288;
pub const RUN_DISK_DEFAULT_MB: u32 = 20_480;
/// Hosts of one allow-list, and the length of one: a DNS name's own limit.
pub const RUN_ALLOWED_HOSTS_MAX: usize = 50;
pub const RUN_ALLOWED_HOST_MAX_BYTES: usize = 253;
pub const RUN_SETUP_COMMANDS_MAX: usize = 10;
pub const RUN_SETUP_COMMAND_MAX_BYTES: usize = 1_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunNetwork {
    /// No network at all.
    #[default]
    None,
    /// Everything the container engine's plain bridge reaches, which includes
    /// the server's own network.
    Open,
    /// HTTP and HTTPS to the named hosts alone, through a proxy of the run's
    /// own. Nothing else has a route.
    AllowList,
    /// Every public address, directly and with every protocol, from a network
    /// of the run's own that refuses all others. Its commands may install
    /// programs in their container. What a Project gets that nobody decided
    /// about.
    Internet,
}

impl RunNetwork {
    /// Whether a run always gets a proxy, which is then its only way out.
    pub fn uses_proxy(self) -> bool {
        self == Self::AllowList
    }
}

/// Where a run's `/workspace` and home directory are kept.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunWorkspaceStorage {
    /// In the container's own memory, within its limit.
    #[default]
    Memory,
    /// In volumes of the container engine made for the run and removed with
    /// it. The daemon watches their size; the engine does not cap it.
    Disk,
}

/// How the server came to an environment it set up itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunEnvironmentSource {
    /// A recipe the server knows.
    Recipe,
    /// A setup agent wrote it, and the server repeated and tried it.
    Agent,
    /// The usual tools only: a change can be written there, not built.
    General,
    /// The same tools, for a repository in which nothing is built.
    NothingToBuild,
}

impl RunEnvironmentSource {
    /// Whether the Project itself was built or installed there.
    pub fn is_tried(self) -> bool {
        matches!(self, Self::Recipe | Self::Agent)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectRunEnvironment {
    pub project_id: String,
    pub enabled: bool,
    /// The container image commands run in. Empty while none was chosen,
    /// which only a disabled environment may be.
    pub image: String,
    pub network: RunNetwork,
    pub memory_mb: u32,
    pub cpus: u32,
    pub command_timeout_seconds: u32,
    pub total_seconds: u32,
    pub setup_commands: Vec<String>,
    /// Paths no agent's change may touch. `None` protects
    /// [`PROTECTED_PATHS_DEFAULT`]; an empty list protects nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protected_paths: Option<Vec<String>>,
    /// How often a step's fixer may try per Task. `None` is
    /// [`FIXER_ATTEMPTS_DEFAULT`]; zero starts none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixer_attempts_max: Option<u32>,
    /// `None` is [`RunWorkspaceStorage::Memory`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_storage: Option<RunWorkspaceStorage>,
    /// `None` is [`RUN_DISK_DEFAULT_MB`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_mb: Option<u32>,
    /// Commands that fill the Project's dependency cache. Without any there
    /// is no cache. Bounded like the setup commands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warm_up_commands: Option<Vec<String>>,
    /// The network of the warm-up alone. `None` is [`RunNetwork::None`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warm_up_network: Option<RunNetwork>,
    /// The tracked branch whose tip the warm-up runs at. `None`, like an
    /// empty name, is the Project's first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warm_up_branch: Option<String>,
    /// Whether each run starts with a writable copy of the cache of its own,
    /// which only a run on disk may.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_copy: Option<bool>,
    /// The hosts a run reaches with [`RunNetwork::AllowList`]: exact names,
    /// or `*.` and a name for everything below it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_hosts: Option<Vec<String>>,
    /// The same for the warm-up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warm_up_allowed_hosts: Option<Vec<String>>,
    /// `None` when a person wrote it. The server renews only its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<RunEnvironmentSource>,
}

impl ProjectRunEnvironment {
    /// What a Project has before an admin sets it up.
    pub fn unconfigured(project_id: &str) -> Self {
        Self {
            project_id: project_id.to_owned(),
            enabled: false,
            image: String::new(),
            network: RunNetwork::Internet,
            memory_mb: RUN_MEMORY_DEFAULT_MB,
            cpus: RUN_CPUS_DEFAULT,
            command_timeout_seconds: RUN_COMMAND_TIMEOUT_DEFAULT_SECONDS,
            total_seconds: RUN_TOTAL_DEFAULT_SECONDS,
            setup_commands: vec![],
            protected_paths: None,
            fixer_attempts_max: None,
            workspace_storage: None,
            disk_mb: None,
            warm_up_commands: None,
            warm_up_network: Some(RunNetwork::Internet),
            warm_up_branch: None,
            cache_copy: None,
            allowed_hosts: None,
            warm_up_allowed_hosts: None,
            source: None,
        }
    }

    pub fn effective_protected_paths(&self) -> Vec<String> {
        self.protected_paths
            .clone()
            .unwrap_or_else(|| PROTECTED_PATHS_DEFAULT.map(str::to_owned).to_vec())
    }

    pub fn effective_fixer_attempts_max(&self) -> u32 {
        self.fixer_attempts_max.unwrap_or(FIXER_ATTEMPTS_DEFAULT)
    }

    pub fn effective_workspace_storage(&self) -> RunWorkspaceStorage {
        self.workspace_storage.unwrap_or_default()
    }

    pub fn effective_disk_mb(&self) -> u32 {
        self.disk_mb.unwrap_or(RUN_DISK_DEFAULT_MB)
    }

    /// What was kept before runs could use the internet: no network was what
    /// nobody had chosen, and the server itself chose a setup's hosts.
    pub fn open_to_the_internet(&mut self) {
        // Such an image is one that a setup of this server made.
        let own_list = self.source.is_some() || self.image.starts_with("termloop-env/");
        if self.network == RunNetwork::None {
            self.network = RunNetwork::Internet;
        }
        match self.effective_warm_up_network() {
            RunNetwork::None => {}
            RunNetwork::AllowList if own_list => {}
            _ => return,
        }
        self.warm_up_network = Some(RunNetwork::Internet);
        self.warm_up_allowed_hosts = None;
    }

    pub fn effective_warm_up_network(&self) -> RunNetwork {
        self.warm_up_network.unwrap_or_default()
    }

    pub fn copies_cache(&self) -> bool {
        self.cache_copy.unwrap_or_default()
    }

    /// Whether the Project has a dependency cache, filled yet or not.
    pub fn has_cache(&self) -> bool {
        self.warm_up_commands
            .as_ref()
            .is_some_and(|commands| !commands.is_empty())
    }

    /// How the cache warm-up runs: like any run, with commands and a network
    /// of its own.
    pub fn for_warm_up(&self) -> Self {
        Self {
            setup_commands: self.warm_up_commands.clone().unwrap_or_default(),
            network: self.effective_warm_up_network(),
            allowed_hosts: hosts_in_use(
                self.effective_warm_up_network(),
                self.warm_up_allowed_hosts.as_ref(),
            ),
            warm_up_branch: self.warm_up_branch.clone(),
            cache_copy: Some(false),
            ..self.for_commands()
        }
    }

    /// Only what decides how commands run, a default like the same value
    /// chosen: changing the rules for changes does not end the runs under way.
    pub fn for_commands(&self) -> Self {
        Self {
            protected_paths: None,
            fixer_attempts_max: None,
            workspace_storage: Some(self.effective_workspace_storage()),
            disk_mb: Some(self.effective_disk_mb()),
            warm_up_commands: None,
            warm_up_network: None,
            warm_up_branch: None,
            cache_copy: Some(self.copies_cache()),
            allowed_hosts: hosts_in_use(self.network, self.allowed_hosts.as_ref()),
            warm_up_allowed_hosts: None,
            ..self.clone()
        }
    }

    /// Whether commands run the same way in both, whatever they may use: the
    /// server's limits can change while a run keeps those it began with.
    pub fn runs_like(&self, other: &Self) -> bool {
        let without_limits = |environment: &Self| Self {
            memory_mb: RUN_MEMORY_DEFAULT_MB,
            cpus: RUN_CPUS_DEFAULT,
            command_timeout_seconds: RUN_COMMAND_TIMEOUT_DEFAULT_SECONDS,
            total_seconds: RUN_TOTAL_DEFAULT_SECONDS,
            disk_mb: None,
            source: None,
            ..environment.for_commands()
        };
        without_limits(self) == without_limits(other)
    }

    /// Whether nothing but the rules for changes and the limits differs.
    pub fn is_same_place(&self, other: &Self) -> bool {
        self.runs_like(other) && self.for_warm_up().runs_like(&other.for_warm_up())
    }

    /// Whether a run that began in `begun` may go on now that the Project has
    /// this one. The server renews its own environments in the background,
    /// which ends no run; what a person changed does.
    pub fn lets_go_on(&self, begun: &Self) -> bool {
        self.runs_like(begun) || (self.enabled && self.source.is_some() && begun.source.is_some())
    }

    /// Whether the Project is built and tested there.
    pub fn is_tried(&self) -> bool {
        self.source.is_none_or(RunEnvironmentSource::is_tried)
    }

    pub fn is_valid(&self) -> bool {
        self.problem().is_none()
    }

    /// What is wrong with it, as text for the admin who set it.
    pub fn problem(&self) -> Option<String> {
        if self.project_id.trim().is_empty() {
            return Some("projectId: missing".into());
        }
        if self.image.is_empty() {
            if self.enabled {
                return Some("image: name the container image commands run in".into());
            }
        } else if !valid_image_reference(&self.image) {
            return Some(
                "image: write an image reference such as node:22-bookworm or ghcr.io/acme/ci@sha256:…"
                    .into(),
            );
        }
        if let Some(problem) = run_limits_problem(
            self.memory_mb,
            self.cpus,
            self.effective_disk_mb(),
            self.command_timeout_seconds,
            self.total_seconds,
        ) {
            return Some(problem);
        }
        for (name, commands) in [
            ("setupCommands", Some(&self.setup_commands)),
            ("warmUpCommands", self.warm_up_commands.as_ref()),
        ] {
            if let Some(problem) = commands.and_then(|commands| commands_problem(name, commands)) {
                return Some(problem);
            }
        }
        for (name, hosts, in_use) in [
            (
                "allowedHosts",
                &self.allowed_hosts,
                self.network == RunNetwork::AllowList,
            ),
            (
                "warmUpAllowedHosts",
                &self.warm_up_allowed_hosts,
                self.effective_warm_up_network() == RunNetwork::AllowList && self.has_cache(),
            ),
        ] {
            let hosts = hosts.as_deref().unwrap_or_default();
            if in_use && hosts.is_empty() {
                return Some(format!(
                    "{name}: name at least one host, or choose no network"
                ));
            }
            if hosts.len() > RUN_ALLOWED_HOSTS_MAX
                || !hosts.iter().all(|host| valid_allowed_host(host))
            {
                return Some(format!(
                    "{name}: at most {RUN_ALLOWED_HOSTS_MAX} host names such as registry.npmjs.org or *.example.com, without a scheme, port, path, or address"
                ));
            }
        }
        if self
            .warm_up_branch
            .as_ref()
            .is_some_and(|branch| !branch.is_empty() && !valid_tracked_branch_name(branch))
        {
            return Some("warmUpBranch: name one of the Project's tracked branches".into());
        }
        if self.copies_cache() && self.effective_workspace_storage() == RunWorkspaceStorage::Memory
        {
            return Some(
                "cacheCopy: a run can only have its own copy of the cache when it keeps its files on disk"
                    .into(),
            );
        }
        if self.protected_paths.as_ref().is_some_and(|paths| {
            paths.len() > PROTECTED_PATHS_MAX
                || !paths.iter().all(|path| valid_protected_path_pattern(path))
        }) {
            return Some(format!(
                "protectedPaths: at most {PROTECTED_PATHS_MAX} patterns such as .github/** or docs/*.md, each relative to the repository and at most {PROTECTED_PATH_PATTERN_MAX_BYTES} bytes"
            ));
        }
        if self
            .fixer_attempts_max
            .is_some_and(|attempts| attempts > FIXER_ATTEMPTS_LIMIT)
        {
            return Some(format!(
                "fixerAttemptsMax: must be between 0 and {FIXER_ATTEMPTS_LIMIT}"
            ));
        }
        None
    }
}

/// What is wrong with the numbers of a run, as text for the admin.
pub type RunLimitsProblem = Option<String>;

pub(crate) fn run_limits_problem(
    memory_mb: u32,
    cpus: u32,
    disk_mb: u32,
    command_timeout_seconds: u32,
    total_seconds: u32,
) -> RunLimitsProblem {
    for (name, value, min, max) in [
        ("memoryMb", memory_mb, RUN_MEMORY_MIN_MB, RUN_MEMORY_MAX_MB),
        ("cpus", cpus, RUN_CPUS_MIN, RUN_CPUS_MAX),
        (
            "commandTimeoutSeconds",
            command_timeout_seconds,
            RUN_COMMAND_TIMEOUT_MIN_SECONDS,
            RUN_COMMAND_TIMEOUT_MAX_SECONDS,
        ),
        (
            "totalSeconds",
            total_seconds,
            RUN_TOTAL_MIN_SECONDS,
            RUN_TOTAL_MAX_SECONDS,
        ),
        ("diskMb", disk_mb, RUN_DISK_MIN_MB, RUN_DISK_MAX_MB),
    ] {
        if !(min..=max).contains(&value) {
            return Some(format!("{name}: must be between {min} and {max}"));
        }
    }
    if command_timeout_seconds > total_seconds {
        return Some(
            "commandTimeoutSeconds: one command cannot take longer than the whole run".into(),
        );
    }
    None
}

/// The hosts that decide anything; those of another network do not.
fn hosts_in_use(network: RunNetwork, hosts: Option<&Vec<String>>) -> Option<Vec<String>> {
    Some(match network {
        RunNetwork::AllowList => hosts.cloned().unwrap_or_default(),
        RunNetwork::None | RunNetwork::Open | RunNetwork::Internet => vec![],
    })
}

/// A lowercase DNS name, or `*.` and one of at least two labels. Never an
/// address: its last label has a letter. It becomes part of a pattern in a
/// proxy's configuration, so nothing else may ever pass.
pub fn valid_allowed_host(value: &str) -> bool {
    let (name, labels_min) = match value.strip_prefix("*.") {
        Some(name) => (name, 2),
        None => (value, 1),
    };
    let labels = name.split('.').collect::<Vec<_>>();
    value.len() <= RUN_ALLOWED_HOST_MAX_BYTES
        && name != "localhost"
        && labels.len() >= labels_min
        && labels.iter().all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        })
        && labels
            .last()
            .is_some_and(|last| last.bytes().any(|byte| byte.is_ascii_lowercase()))
}

pub(crate) fn commands_problem(name: &str, commands: &[String]) -> Option<String> {
    if commands.len() > RUN_SETUP_COMMANDS_MAX {
        return Some(format!("{name}: at most {RUN_SETUP_COMMANDS_MAX} commands"));
    }
    commands
        .iter()
        .any(|command| {
            command.trim().is_empty()
                || command.len() > RUN_SETUP_COMMAND_MAX_BYTES
                || command.chars().any(char::is_control)
        })
        .then(|| {
            format!("{name}: each command is one line of 1 to {RUN_SETUP_COMMAND_MAX_BYTES} bytes")
        })
}

/// `[host[:port]/]path[:tag][@sha256:digest]`, strictly: it becomes one
/// argument of the container program, so it can never start like an option.
pub fn valid_image_reference(value: &str) -> bool {
    if value.is_empty() || value.len() > RUN_IMAGE_MAX_BYTES {
        return false;
    }
    let (name, digest) = match value.split_once('@') {
        Some((name, digest)) => (name, Some(digest)),
        None => (value, None),
    };
    if digest.is_some_and(|digest| {
        digest.strip_prefix("sha256:").is_none_or(|hex| {
            hex.len() != 64
                || !hex
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
    }) {
        return false;
    }
    let last_component = name.rfind('/').map_or(0, |index| index + 1);
    let (path, tag) = match name[last_component..].find(':') {
        Some(colon) => (
            &name[..last_component + colon],
            Some(&name[last_component + colon + 1..]),
        ),
        None => (name, None),
    };
    if tag.is_some_and(|tag| !valid_tag(tag)) {
        return false;
    }
    match path.split_once('/') {
        Some((host, rest)) if host.contains(['.', ':']) || host == "localhost" => {
            valid_registry(host) && valid_path(rest)
        }
        _ => valid_path(path),
    }
}

fn valid_tag(tag: &str) -> bool {
    tag.len() <= 128
        && tag
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        && tag
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

fn valid_registry(host: &str) -> bool {
    let (name, port) = match host.split_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (host, None),
    };
    port.is_none_or(|port| port.parse::<u16>().is_ok_and(|port| port > 0))
        && name.split('.').all(|label| {
            label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                && !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
        })
}

fn valid_path(path: &str) -> bool {
    let alphanumeric = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    path.split('/').all(|component| {
        let bytes = component.as_bytes();
        bytes.first().copied().is_some_and(alphanumeric)
            && bytes.last().copied().is_some_and(alphanumeric)
            && bytes
                .iter()
                .all(|byte| alphanumeric(*byte) || matches!(byte, b'.' | b'_' | b'-'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn environment() -> ProjectRunEnvironment {
        ProjectRunEnvironment {
            enabled: true,
            image: "node:22".into(),
            setup_commands: vec!["npm ci".into()],
            ..ProjectRunEnvironment::unconfigured("project")
        }
    }

    #[test]
    fn image_references_are_strict() {
        let digest = "a".repeat(64);
        for valid in [
            "alpine".to_owned(),
            "node:22-bookworm".into(),
            "library/node".into(),
            "ghcr.io/acme/ci-image:v1.2_3".into(),
            "localhost:5000/ci".into(),
            "registry.example.com:443/a/b/c".into(),
            format!("alpine@sha256:{digest}"),
            format!("ghcr.io/acme/ci:1@sha256:{digest}"),
        ] {
            assert!(valid_image_reference(&valid), "{valid}");
        }
        for invalid in [
            String::new(),
            "--privileged".into(),
            "-v".into(),
            "Alpine".into(),
            "alpine latest".into(),
            "alpine:".into(),
            "alpine:-x".into(),
            "alpine@sha256:abc".into(),
            format!("alpine@md5:{digest}"),
            "a//b".into(),
            "/a".into(),
            "a/".into(),
            "https://ghcr.io/a".into(),
            "host.io:99999/a".into(),
            "-host.io/a".into(),
            "alpine;id".into(),
            "alpine\n".into(),
            "$(id)".into(),
            "a".repeat(256),
        ] {
            assert!(!valid_image_reference(&invalid), "{invalid:?}");
        }
    }

    #[test]
    fn limits_and_setup_commands_are_bounded() {
        assert!(environment().is_valid());
        assert!(ProjectRunEnvironment::unconfigured("project").is_valid());
        type Change = fn(&mut ProjectRunEnvironment);
        let changes: [Change; 29] = [
            |value| value.network = RunNetwork::AllowList,
            |value| {
                value.network = RunNetwork::AllowList;
                value.allowed_hosts = Some(vec![]);
            },
            |value| value.allowed_hosts = Some(vec!["a.example".into(); RUN_ALLOWED_HOSTS_MAX + 1]),
            |value| value.warm_up_allowed_hosts = Some(vec!["https://a.example".into()]),
            |value| {
                value.warm_up_commands = Some(vec!["true".into()]);
                value.warm_up_network = Some(RunNetwork::AllowList);
            },
            |value| value.warm_up_commands = Some(vec!["true".into(); RUN_SETUP_COMMANDS_MAX + 1]),
            |value| value.warm_up_commands = Some(vec!["a\nb".into()]),
            |value| value.warm_up_branch = Some("--upload-pack=x".into()),
            |value| value.warm_up_branch = Some(" main".into()),
            |value| value.cache_copy = Some(true),
            |value| value.disk_mb = Some(RUN_DISK_MIN_MB - 1),
            |value| value.disk_mb = Some(RUN_DISK_MAX_MB + 1),
            |value| value.protected_paths = Some(vec!["../x".into()]),
            |value| value.protected_paths = Some(vec!["a".into(); PROTECTED_PATHS_MAX + 1]),
            |value| value.fixer_attempts_max = Some(FIXER_ATTEMPTS_LIMIT + 1),
            |value| value.project_id.clear(),
            |value| value.image.clear(),
            |value| value.memory_mb = RUN_MEMORY_MIN_MB - 1,
            |value| value.memory_mb = RUN_MEMORY_MAX_MB + 1,
            |value| value.cpus = 0,
            |value| value.cpus = RUN_CPUS_MAX + 1,
            |value| value.command_timeout_seconds = RUN_COMMAND_TIMEOUT_MIN_SECONDS - 1,
            |value| value.command_timeout_seconds = RUN_COMMAND_TIMEOUT_MAX_SECONDS + 1,
            |value| value.command_timeout_seconds = value.total_seconds + 1,
            |value| value.total_seconds = RUN_TOTAL_MAX_SECONDS + 1,
            |value| value.setup_commands = vec!["true".into(); RUN_SETUP_COMMANDS_MAX + 1],
            |value| value.setup_commands = vec!["x".repeat(RUN_SETUP_COMMAND_MAX_BYTES + 1)],
            |value| value.setup_commands = vec![" ".into()],
            |value| value.setup_commands = vec!["a\nb".into()],
        ];
        for (index, change) in changes.into_iter().enumerate() {
            let mut value = environment();
            change(&mut value);
            assert!(!value.is_valid(), "change {index}");
        }
    }

    #[test]
    fn choosing_a_default_changes_nothing_for_a_run_under_way() {
        let mut chosen = environment();
        chosen.workspace_storage = Some(RunWorkspaceStorage::Memory);
        chosen.disk_mb = Some(RUN_DISK_DEFAULT_MB);
        assert_ne!(chosen, environment());
        assert_eq!(chosen.for_commands(), environment().for_commands());
        chosen.workspace_storage = Some(RunWorkspaceStorage::Disk);
        assert_ne!(chosen.for_commands(), environment().for_commands());
    }

    #[test]
    fn allowed_hosts_are_plain_names() {
        for valid in [
            "registry.npmjs.org",
            "*.nuget.org",
            "nexus",
            "a-1.example",
            "xn--bcher-kva.example",
        ] {
            assert!(valid_allowed_host(valid), "{valid}");
        }
        let long = format!("{}.example", "a".repeat(64));
        let longer = format!("{}com", "a.".repeat(126));
        for invalid in [
            "",
            "*",
            "*.",
            "*.com",
            "a.*.com",
            "*a.example.com",
            "**.example.com",
            ".example.com",
            "example.com.",
            "a..b",
            "-a.example",
            "a-.example",
            "Example.com",
            "https://example.com",
            "example.com:443",
            "example.com/x",
            "10.0.0.1",
            "*.0.0.1",
            "0x7f.1",
            "[::1]",
            "localhost",
            "a b.example",
            "a.example\nhttp_access allow all",
            "a.example$",
            "bücher.example",
            &long,
            &longer,
        ] {
            assert!(!valid_allowed_host(invalid), "{invalid:?}");
        }
        assert_eq!(longer.len(), RUN_ALLOWED_HOST_MAX_BYTES + 2);
    }

    #[test]
    fn a_list_counts_only_for_the_network_that_uses_it() {
        let mut value = environment();
        value.allowed_hosts = Some(vec!["registry.npmjs.org".into()]);
        value.warm_up_allowed_hosts = Some(vec!["*.nuget.org".into()]);
        assert!(value.is_valid());
        assert_eq!(value.for_commands(), environment().for_commands());
        value.network = RunNetwork::AllowList;
        value.warm_up_network = Some(RunNetwork::AllowList);
        value.warm_up_commands = Some(vec!["npm ci".into()]);
        assert!(value.is_valid());
        assert_eq!(
            value.for_commands().allowed_hosts.unwrap(),
            ["registry.npmjs.org"]
        );
        assert_eq!(value.for_warm_up().allowed_hosts.unwrap(), ["*.nuget.org"]);
    }

    #[test]
    fn a_warm_up_runs_like_a_run_with_its_own_commands_and_network() {
        let mut value = environment();
        assert!(!value.has_cache());
        value.warm_up_commands = Some(vec![]);
        assert!(!value.has_cache());
        value.network = RunNetwork::None;
        value.warm_up_commands = Some(vec!["npm ci --cache /cache".into()]);
        value.warm_up_network = Some(RunNetwork::Open);
        value.warm_up_branch = Some(String::new());
        value.workspace_storage = Some(RunWorkspaceStorage::Disk);
        value.cache_copy = Some(true);
        assert!(value.is_valid() && value.has_cache());
        let run = value.for_commands();
        assert_eq!(run.network, RunNetwork::None);
        assert!(run.copies_cache() && !run.has_cache());
        let warm_up = value.for_warm_up();
        assert_eq!(warm_up.setup_commands, ["npm ci --cache /cache"]);
        assert_eq!(warm_up.network, RunNetwork::Open);
        assert!(!warm_up.copies_cache());
        assert_eq!(
            ProjectRunEnvironment {
                setup_commands: run.setup_commands.clone(),
                network: run.network,
                warm_up_branch: None,
                cache_copy: run.cache_copy,
                ..warm_up
            },
            run
        );
    }
}
