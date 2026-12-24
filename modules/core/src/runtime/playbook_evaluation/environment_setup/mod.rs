//! Setting up a Project's run environment with one button. The server reads
//! the repository, proposes what it found, and does exactly that once an
//! admin pressed for it.
//!
//! The repository contributes version numbers and names from closed lists,
//! and nothing else: see `versions.rs` for the numbers, `files.rs` for the
//! names, and `recipe.rs` for the text that comes of them.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};
use termloop_domain::{
    EnvironmentTool, ProjectRunEnvironment, RUN_CPUS_MAX, RUN_MEMORY_MAX_MB, RUN_MEMORY_MIN_MB,
    RunNetwork, RunWorkspaceStorage,
};

use super::run_container::images::{EngineMachine, EnvironmentImage};
use super::run_container::proxy::AllowListState;
use super::run_container::{ContainerProgram, ContainerRuntime, ContainerRuntimeState};
use super::workspace::EvaluationWorkspaceProvider;
use crate::container_engine::computer_memory_mb;
use crate::container_engine::sizing::{self, Need};
use crate::project_run_environment::with_effective_settings;
use crate::task_source::pull_request_verdicts::sha256_hex;
use crate::{CoreError, CoreRuntime, required_string};
use files::Files;
use recipe::{DOCKER_HUB, Download, DownloadKind, Missing, MissingReason, Note, Recipe};

mod compiled;
pub(crate) mod files;
mod java;
mod node;
mod python;
mod recipe;
mod rust;
pub mod set_up;
mod versions;

/// Kept for the server itself, beside a quarter of the machine.
const SERVER_MEMORY_MB: u32 = 2_048;
const COMPILING_CPUS: u32 = 4;
const USUAL_CPUS: u32 = 2;
/// Compiled programs leave gigabytes of parts behind.
const COMPILING_DISK_MB: u32 = 40_960;
const USUAL_DISK_MB: u32 = 20_480;
const COMPILING_SECONDS: (u32, u32) = (1_800, 3_600);
const USUAL_SECONDS: (u32, u32) = (600, 1_800);
/// What the dependencies and the trial may take, beside the images.
const WORK_DISK_MB: u64 = 10_240;
/// Of a downloaded image, once it is unpacked and copied.
const UNPACKED: u64 = 4;
const PROXY_IMAGE_MB: u32 = 90;
const MISSING_MAX: usize = 20;

/// Languages the server sees but has no recipe for.
const NOT_SUPPORTED: [(&str, &str); 17] = [
    ("Gemfile", "Ruby"),
    ("composer.json", "PHP"),
    ("mix.exs", "Elixir"),
    ("Package.swift", "Swift"),
    ("pubspec.yaml", "Dart"),
    ("build.sbt", "Scala"),
    ("deno.json", "Deno"),
    ("deno.jsonc", "Deno"),
    ("CMakeLists.txt", "C and C++ with CMake"),
    ("stack.yaml", "Haskell"),
    ("build.zig", "Zig"),
    ("Podfile", "CocoaPods"),
    ("dune-project", "OCaml"),
    ("project.clj", "Clojure"),
    ("rebar.config", "Erlang"),
    ("Project.toml", "Julia"),
    ("shard.yml", "Crystal"),
];

/// One look at a Project, to be run outside the core lock.
pub struct EnvironmentDetection {
    provider: Option<Arc<dyn EvaluationWorkspaceProvider>>,
    containers: Option<Arc<ContainerRuntime>>,
    project_id: String,
    project_folder: PathBuf,
    branch: Option<String>,
    saved: Option<ProjectRunEnvironment>,
    /// What runs of the Project need, once enough were measured.
    measured: Option<Need>,
}

/// What the look found.
pub struct DetectedEnvironment {
    proposal: Option<Proposal>,
    missing: Vec<Missing>,
}

pub(super) struct Proposal {
    hash: String,
    branch: String,
    commit: String,
    recipe: Recipe,
    dockerfile: String,
    image_hash: String,
    environment: ProjectRunEnvironment,
    /// What was saved when it was made.
    replaces: Option<ProjectRunEnvironment>,
    has_room: bool,
    shown: Value,
}

impl DetectedEnvironment {
    fn without(reason: MissingReason) -> Self {
        Self {
            proposal: None,
            missing: vec![Missing::because(reason)],
        }
    }

    /// A look whose worker did not come back.
    pub fn lost() -> Self {
        Self::without(MissingReason::RepositoryUnreadable)
    }

    pub fn to_json(&self) -> Value {
        let mut found = json!({});
        if let Some(proposal) = &self.proposal {
            found["proposal"] = proposal.shown.clone();
        }
        if !self.missing.is_empty() {
            found["missing"] = json!(self.missing);
        }
        found
    }
}

impl EnvironmentDetection {
    /// Blocking: Git, the network, and the container engine.
    pub fn run(self) -> DetectedEnvironment {
        let Some(branch) = &self.branch else {
            return DetectedEnvironment::without(MissingReason::NoTrackedBranch);
        };
        let read = self.provider.as_ref().and_then(|provider| {
            provider
                .read_branch(&self.project_id, &self.project_folder, branch)
                .ok()
        });
        let Some((commit, found)) = read else {
            return DetectedEnvironment::without(MissingReason::RepositoryUnreadable);
        };
        let mut recipe = recognise(&Files::new(found));
        let mut missing = std::mem::take(&mut recipe.missing);
        missing.truncate(MISSING_MAX);
        if recipe.tools.is_empty() && missing.is_empty() {
            return DetectedEnvironment::without(MissingReason::NothingRecognised);
        }
        if recipe.impossible || recipe.tools.is_empty() {
            return DetectedEnvironment {
                proposal: None,
                missing,
            };
        }
        match self.propose(branch, commit, recipe) {
            Ok(proposal) => DetectedEnvironment {
                proposal: Some(proposal),
                missing,
            },
            Err(reason) => DetectedEnvironment::without(reason),
        }
    }

    fn propose(
        &self,
        branch: &str,
        commit: String,
        mut recipe: Recipe,
    ) -> Result<Proposal, MissingReason> {
        let unavailable = MissingReason::ContainerRuntimeUnavailable;
        let containers = self.containers.as_ref().ok_or(unavailable)?;
        if containers.program() != ContainerProgram::Docker {
            return Err(MissingReason::ContainerEngineUnsupported);
        }
        if containers.availability() != ContainerRuntimeState::Available {
            return Err(unavailable);
        }
        let allow_list = containers.allow_list_state();
        if allow_list == AllowListState::Unsupported {
            return Err(MissingReason::ContainerEngineUnsupported);
        }
        let machine = containers.machine().ok_or(unavailable)?;
        let dockerfile = recipe.dockerfile();
        let image_hash = sha256_hex(dockerfile.as_bytes());
        let image = containers
            .environment_image_name(&image_hash)
            .ok_or(unavailable)?;
        recipe.with_base();
        if containers
            .environment_image(&image_hash)
            .ok_or(unavailable)?
            == EnvironmentImage::Ready
        {
            recipe.notes.insert(Note::ImageReady);
            recipe
                .downloads
                .retain(|download| download.kind == DownloadKind::Dependencies);
        }
        // It holds the downloads of dependencies to their hosts.
        if allow_list == AllowListState::ProxyImageMissing && !recipe.warm_up.is_empty() {
            recipe.downloads.push(Download {
                kind: DownloadKind::Image,
                what: containers.proxy_image().to_owned(),
                from: registry_of(containers.proxy_image()).to_owned(),
                size_mb: Some(PROXY_IMAGE_MB),
            });
        }
        let environment = self.environment(branch, image, &mut recipe, machine);
        // Everything in it is this server's own, so this cannot happen; if it
        // does, nothing is proposed.
        if environment.problem().is_some() {
            return Err(MissingReason::NothingRecognised);
        }
        let free_mb = machine.free_disk_mb.or_else(|| {
            recipe.notes.insert(Note::DiskUnknown);
            containers.free_state_disk_mb()
        });
        let needed_mb = recipe
            .downloads
            .iter()
            .filter_map(|download| download.size_mb)
            .map(u64::from)
            .sum::<u64>()
            * UNPACKED
            + WORK_DISK_MB;
        if self
            .saved
            .as_ref()
            .is_some_and(|saved| saved.enabled || !saved.image.is_empty())
        {
            recipe.notes.insert(Note::ReplacesEnvironment);
        }
        let mut shown = json!({
            "branch": branch,
            "tools": recipe.tools,
            "downloads": recipe.downloads,
            "configuration": with_effective_settings(environment.clone()),
            "notes": recipe.notes,
        });
        // What is done but not shown word by word belongs to it as well. The
        // commit does not: a push that changes nothing here is no other
        // proposal.
        let hash = sha256_hex(
            json!([shown, dockerfile, recipe.build, self.saved])
                .to_string()
                .as_bytes(),
        );
        // Advice, and no part of what is done.
        let need = self.measured.clone().unwrap_or_else(|| {
            let size = self
                .provider
                .as_ref()
                .and_then(|provider| provider.source_size(&self.project_folder, &commit));
            sizing::guess(
                recipe.memory_mb.iter().copied().max().unwrap_or_default(),
                recipe.tools.iter().filter_map(|tool| language(tool.name)),
                size.as_ref(),
            )
        });
        shown["sizing"] = json!(sizing::sizing(need, Some(machine), computer_memory_mb()));
        shown["hash"] = json!(hash);
        shown["commit"] = json!(commit);
        Ok(Proposal {
            hash,
            branch: branch.to_owned(),
            commit,
            recipe,
            dockerfile,
            image_hash,
            environment,
            replaces: self.saved.clone(),
            has_room: free_mb.is_none_or(|free| free >= needed_mb),
            shown,
        })
    }

    fn environment(
        &self,
        branch: &str,
        image: String,
        recipe: &mut Recipe,
        machine: EngineMachine,
    ) -> ProjectRunEnvironment {
        let wanted_memory = recipe.memory_mb.iter().copied().max().unwrap_or_default();
        let kept = SERVER_MEMORY_MB.max(machine.memory_mb / 4);
        let memory_mb = wanted_memory
            .min(machine.memory_mb.saturating_sub(kept))
            .clamp(RUN_MEMORY_MIN_MB, RUN_MEMORY_MAX_MB);
        if memory_mb < wanted_memory {
            recipe.notes.insert(Note::MemoryTight);
        }
        let (wanted_cpus, disk_mb, (command_seconds, total_seconds)) = if recipe.compiles {
            (COMPILING_CPUS, COMPILING_DISK_MB, COMPILING_SECONDS)
        } else {
            (USUAL_CPUS, USUAL_DISK_MB, USUAL_SECONDS)
        };
        let cpus = wanted_cpus
            .min(machine.cpus.saturating_sub(1))
            .clamp(1, RUN_CPUS_MAX);
        if cpus < wanted_cpus {
            recipe.notes.insert(Note::CpusTight);
        }
        let fetches = !recipe.warm_up.is_empty();
        ProjectRunEnvironment {
            enabled: true,
            image,
            network: RunNetwork::None,
            memory_mb,
            cpus,
            command_timeout_seconds: command_seconds,
            total_seconds,
            setup_commands: recipe.set_up.clone(),
            // What an admin decided about changes is not this one's to undo.
            protected_paths: self
                .saved
                .as_ref()
                .and_then(|saved| saved.protected_paths.clone()),
            fixer_attempts_max: self
                .saved
                .as_ref()
                .and_then(|saved| saved.fixer_attempts_max),
            workspace_storage: Some(RunWorkspaceStorage::Disk),
            disk_mb: Some(disk_mb),
            warm_up_commands: Some(recipe.warm_up.clone()),
            warm_up_network: Some(if fetches {
                RunNetwork::AllowList
            } else {
                RunNetwork::None
            }),
            warm_up_branch: Some(branch.to_owned()),
            cache_copy: Some(fetches),
            allowed_hosts: Some(vec![]),
            warm_up_allowed_hosts: Some(
                recipe.hosts.iter().map(|host| (*host).to_owned()).collect(),
            ),
            ..ProjectRunEnvironment::unconfigured(&self.project_id)
        }
    }
}

/// What a tool builds. `None` for one that only fetches or runs others.
fn language(tool: EnvironmentTool) -> Option<&'static str> {
    Some(match tool {
        EnvironmentTool::Node => "Node.js",
        EnvironmentTool::Rust => "Rust",
        EnvironmentTool::Python => "Python",
        EnvironmentTool::Go => "Go",
        EnvironmentTool::Dotnet => ".NET",
        EnvironmentTool::Java => "Java",
        _ => return None,
    })
}

fn recognise(files: &Files) -> Recipe {
    let mut recipe = Recipe::default();
    if files.incomplete {
        recipe.notes.insert(Note::FolderSkipped);
    }
    rust::add(files, &mut recipe);
    compiled::add_go(files, &mut recipe);
    compiled::add_dotnet(files, &mut recipe);
    java::add(files, &mut recipe);
    node::add(files, &mut recipe);
    python::add(files, &mut recipe);
    for (file, language) in NOT_SUPPORTED {
        if let Some((path, _)) = files.named(|name| name == file).first() {
            recipe.mentions(MissingReason::ToolUnsupported, language, None, path);
        }
    }
    recipe
}

fn registry_of(image: &str) -> &str {
    image
        .split_once('/')
        .map(|(host, _)| host)
        .filter(|host| host.contains(['.', ':']) || *host == "localhost")
        .unwrap_or(DOCKER_HUB)
}

impl CoreRuntime {
    /// What `project.runEnvironmentDetect` looks at.
    pub fn plan_environment_detection(
        &self,
        params: &Value,
    ) -> Result<EnvironmentDetection, CoreError> {
        let project_id = required_string(params, "projectId")?;
        let project_folder = self.project_folder(&project_id)?;
        let pool = &self.playbook_evaluation.workspaces;
        Ok(EnvironmentDetection {
            provider: pool.provider.clone(),
            containers: pool.containers.clone(),
            branch: self.tracked_branches(&project_id).into_iter().next(),
            saved: self.saved_run_environment(&project_id).cloned(),
            measured: self
                .engine_project(&project_id)
                .filter(|project| project.measured.is_some())
                .map(|project| project.need(false)),
            project_folder,
            project_id,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests;
