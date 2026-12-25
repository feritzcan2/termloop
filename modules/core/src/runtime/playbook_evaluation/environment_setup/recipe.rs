//! What a setup makes: the text of an image, the commands around it, and what
//! people are told of both.
//!
//! Every word of the text is written in this code, but for version numbers.
//! Its images are official ones of Docker Hub and of mcr.microsoft.com; other
//! programs come from the registry of their own makers, pinned by version,
//! through an installer that checks what it got against the checksum that
//! registry publishes. No step of a recipe runs a shell.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use termloop_domain::{EnvironmentTool, InstalledTool, RUN_SETUP_COMMANDS_MAX};

use crate::runtime::playbook_evaluation::run_container::image_build::ImagePlan;
use crate::runtime::playbook_evaluation::run_container::trial::Probe;

/// Compilers, Git, and the headers most native packages need.
pub(crate) const BASE_IMAGE: &str = "buildpack-deps:bookworm";
const BASE_IMAGE_MB: u32 = 350;
pub(super) const DOCKER_HUB: &str = "docker.io";
pub(super) const MICROSOFT: &str = "mcr.microsoft.com";
/// Where runs find their own copy of the cache; a warm-up fills `/cache`.
pub(super) const RUN_CACHE: &str = "/home/termloop/cache";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Note {
    ReplacesEnvironment,
    VersionNotStated,
    MemoryTight,
    CpusTight,
    DiskUnknown,
    NoLockfile,
    FolderSkipped,
    ImageReady,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum MissingReason {
    NothingRecognised,
    VersionUnsupported,
    VersionUnreadable,
    ToolUnsupported,
    NoTrackedBranch,
    RepositoryUnreadable,
    ContainerRuntimeUnavailable,
    ContainerEngineUnsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Missing {
    pub(crate) reason: MissingReason,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) tool: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) found_in: Option<String>,
}

impl Missing {
    pub(crate) fn because(reason: MissingReason) -> Self {
        Self {
            reason,
            tool: None,
            version: None,
            found_in: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum DownloadKind {
    Image,
    Tool,
    Dependencies,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Download {
    pub(crate) kind: DownloadKind,
    pub(crate) what: String,
    pub(crate) from: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) size_mb: Option<u32>,
}

#[derive(Default)]
pub(crate) struct Recipe {
    pub(crate) tools: Vec<InstalledTool>,
    pub(crate) missing: Vec<Missing>,
    /// Something without which the Project's own language does not work, so
    /// there is nothing to propose.
    pub(crate) impossible: bool,
    /// Some of its dependencies are not there in a run.
    pub(crate) unfetched: bool,
    pub(crate) notes: BTreeSet<Note>,
    pub(crate) downloads: Vec<Download>,
    /// Folders of images to copy, in order.
    copies: Vec<(String, &'static str)>,
    /// Those of them that are no reason to give up.
    optional: Vec<String>,
    installs: Vec<Vec<String>>,
    environment: BTreeMap<&'static str, String>,
    paths: Vec<&'static str>,
    pub(crate) warm_up: Vec<String>,
    /// Lays the dependencies out for each run, from the cache.
    pub(crate) set_up: Vec<String>,
    pub(crate) hosts: BTreeSet<&'static str>,
    pub(crate) probes: Vec<Probe>,
    pub(crate) build: Option<String>,
    /// What each language wants.
    pub(crate) memory_mb: Vec<u32>,
    pub(crate) compiles: bool,
}

impl Recipe {
    /// The usual tools and nothing of the Project.
    pub(super) fn general() -> Self {
        let mut recipe = Self::default();
        recipe.answers("git --version", "git version".into());
        recipe
    }

    pub(super) fn tool(
        &mut self,
        name: EnvironmentTool,
        version: impl ToString,
        found_in: Option<String>,
    ) {
        if found_in.is_none() {
            self.notes.insert(Note::VersionNotStated);
        }
        self.tools.push(InstalledTool {
            name,
            version: version.to_string(),
            found_in,
        });
    }

    /// Nothing is proposed for a Project whose language lacks this.
    pub(super) fn lacks(
        &mut self,
        reason: MissingReason,
        tool: &'static str,
        version: Option<&str>,
        found_in: &str,
    ) {
        self.impossible = true;
        self.mentions(reason, tool, version, found_in);
    }

    pub(super) fn mentions(
        &mut self,
        reason: MissingReason,
        tool: &'static str,
        version: Option<&str>,
        found_in: &str,
    ) {
        self.missing.push(Missing {
            reason,
            tool: Some(tool),
            version: version.and_then(shown_version),
            found_in: Some(found_in.to_owned()),
        });
    }

    pub(super) fn copy(
        &mut self,
        image: String,
        folder: &'static str,
        from: &'static str,
        size_mb: u32,
    ) {
        self.downloads.push(Download {
            kind: DownloadKind::Image,
            what: image.clone(),
            from: from.into(),
            size_mb: Some(size_mb),
        });
        self.copies.push((image, folder));
    }

    /// The same, for what the Project can do without when it does not come.
    pub(super) fn copies_if_there(
        &mut self,
        image: String,
        folder: &'static str,
        from: &'static str,
        size_mb: u32,
    ) {
        self.optional.push(image.clone());
        self.copy(image, folder, from, size_mb);
    }

    /// Another folder of an image that is copied from already.
    pub(super) fn also_copies(&mut self, image: String, folder: &'static str) {
        self.copies.push((image, folder));
    }

    /// One command of the image, as an argument vector.
    pub(super) fn install(
        &mut self,
        what: String,
        from: &'static str,
        size_mb: u32,
        command: &[&str],
    ) {
        self.downloads.push(Download {
            kind: DownloadKind::Tool,
            what,
            from: from.into(),
            size_mb: Some(size_mb),
        });
        self.runs(command);
    }

    pub(super) fn runs(&mut self, command: &[&str]) {
        self.installs
            .push(command.iter().map(|word| (*word).to_owned()).collect());
    }

    pub(super) fn sets(&mut self, variable: &'static str, value: impl Into<String>) {
        self.environment.insert(variable, value.into());
    }

    pub(super) fn finds_programs_in(&mut self, folder: &'static str) {
        self.paths.push(folder);
    }

    pub(super) fn fetches(&mut self, tool: &'static str, hosts: &[&'static str], command: String) {
        for host in hosts {
            if self.hosts.insert(host) {
                self.downloads.push(Download {
                    kind: DownloadKind::Dependencies,
                    what: tool.into(),
                    from: (*host).into(),
                    size_mb: None,
                });
            }
        }
        if self.warm_up.len() < RUN_SETUP_COMMANDS_MAX {
            self.warm_up.push(command);
        } else {
            self.notes.insert(Note::FolderSkipped);
        }
    }

    pub(super) fn lays_out(&mut self, command: String) {
        if self.set_up.len() < RUN_SETUP_COMMANDS_MAX {
            self.set_up.push(command);
        }
    }

    pub(super) fn answers(&mut self, command: &str, says: String) {
        self.probes.push(Probe {
            command: command.into(),
            says,
        });
    }

    /// The first language found is the one that is tried.
    pub(super) fn builds_with(&mut self, command: String) {
        self.build.get_or_insert(command);
    }

    /// The base image, which every setup has.
    pub(super) fn with_base(&mut self) {
        self.downloads.insert(
            0,
            Download {
                kind: DownloadKind::Image,
                what: BASE_IMAGE.into(),
                from: DOCKER_HUB.into(),
                size_mb: Some(BASE_IMAGE_MB),
            },
        );
    }

    pub(crate) fn image_plan(&self) -> ImagePlan {
        let owned = |(name, value): (&&str, &String)| ((*name).to_owned(), value.clone());
        ImagePlan {
            base: BASE_IMAGE.into(),
            copies: self
                .copies
                .iter()
                .map(|(image, folder)| (image.clone(), (*folder).to_owned()))
                .collect(),
            optional: self.optional.clone(),
            commands: self.installs.clone(),
            script: None,
            environment: self.environment.iter().map(owned).collect(),
            paths: self.paths.iter().map(|path| (*path).to_owned()).collect(),
        }
    }

    /// Whether it covers what the repository is written in. A language at its
    /// root without a recipe is not made up for by another one.
    pub(crate) fn is_complete(&self) -> bool {
        let at_root = |missing: &Missing| {
            missing
                .found_in
                .as_deref()
                .is_none_or(|path| !path.contains('/'))
        };
        !self.impossible
            && !self.unfetched
            && !self.tools.is_empty()
            && !self.missing.iter().any(at_root)
    }
}

/// What the repository wrote where a version should be, when that can be
/// shown at all.
fn shown_version(text: &str) -> Option<String> {
    let text = text.trim();
    ((1..=64).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b" .,<>=~^|*/+_-".contains(&byte)))
    .then(|| text.to_owned())
}

/// `command` from the cache alone, so that a run gets what the setup tried,
/// and with the network when a change needs more than that holds.
pub(super) fn cache_first(command: &str, offline: &str) -> String {
    format!("{{ {command} {offline} || {command}; }}")
}

/// `command` in a folder of the repository, whose name `files.rs` checked.
pub(super) fn inside(folder: &str, command: &str) -> String {
    if folder.is_empty() {
        command.to_owned()
    } else {
        format!("cd {folder} && {command}")
    }
}
