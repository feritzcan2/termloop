//! Setting up a Project's run environment. The server reads the repository and
//! prepares what it found by itself, see `automation.rs`; an admin can also
//! look at the proposal and press for exactly that.
//!
//! The repository contributes version numbers and names from closed lists,
//! and nothing else: see `versions.rs` for the numbers, `files.rs` for the
//! names, and `recipe.rs` for the text that comes of them.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use termloop_domain::{
    AgentDockerNeed, EnvironmentTool, ProjectRunEnvironment, RunEnvironmentSource, RunNetwork,
    RunWorkspaceStorage, SharedRunLimits,
};

use super::pull_request_facts::PullRequestFactsSource;
use super::workspace::EvaluationWorkspaceProvider;
use crate::container_engine::computer_memory_mb;
use crate::container_engine::limits;
use crate::container_engine::sizing::{self, Need};
use crate::project_run_environment::with_effective_settings;
use crate::task_source::pull_request_verdicts::sha256_hex;
use crate::{CoreError, CoreRuntime, required_string};
use files::{Files, SourceSize};
use recipe::{DOCKER_HUB, Download, DownloadKind, Missing, MissingReason, Note, Recipe};
use termloop_gitio::TreeFiles;
use termloop_teams_containers::image_build::ImagePlan;
use termloop_teams_containers::images::{EngineMachine, EnvironmentImage};
use termloop_teams_containers::proxy::AllowListState;
use termloop_teams_containers::{ContainerProgram, ContainerRuntime, ContainerRuntimeState};

pub mod agent;
pub(crate) mod automation;
mod compiled;
mod configuration;
pub(crate) mod docker;
mod docker_need;
pub(crate) mod files;
mod java;
mod node;
mod python;
mod recipe;
mod registry_wait;
mod rust;
pub mod set_up;
mod versions;

const COMPILING_CPUS: u32 = 4;
/// What the dependencies and the trial may take, beside the images.
const WORK_DISK_MB: u64 = 10_240;
/// Of a downloaded image, once it is unpacked and copied.
const UNPACKED: u64 = 4;
const PROXY_IMAGE_MB: u32 = 90;
const PRIVACY_TIMEOUT: Duration = Duration::from_secs(8);
const MISSING_MAX: usize = 20;
/// Changes when the server makes images in another way, which renews them.
const IMAGE_LAYOUT: u32 = 1;
/// The usual tools without any of the Project's.
const GENERAL_MEMORY_MB: u32 = 1_024;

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
    /// What an admin chose for every job, if anything.
    chosen_limits: Option<SharedRunLimits>,
    /// Who says whether the repository is private.
    facts_source: Option<Arc<dyn PullRequestFactsSource>>,
    /// Its jobs have a Docker, whose image has to be there.
    has_docker: bool,
}

/// What the look found.
pub struct DetectedEnvironment {
    proposal: Option<Proposal>,
    missing: Vec<Missing>,
    survey: Option<Survey>,
    /// The private registries it names, when the repository could be read.
    registries: Option<termloop_teams_registry::named::NamedRegistries>,
}

/// What decides about an environment nobody asks for.
pub(super) struct Survey {
    commit: String,
    /// Of everything in the repository that decides the environment.
    fingerprint: String,
    /// Of its lockfiles, by which the dependency cache can be out of date.
    dependencies: String,
    /// Whether the recipe covers all the repository is written in.
    is_complete: bool,
    has_nothing_to_build: bool,
    /// The Project's saved image is not on the engine any more.
    lost_image: bool,
    general: Option<Proposal>,
    docker_need: Option<AgentDockerNeed>,
    /// `None` when nobody could say, or nothing needs to know.
    is_private: Option<bool>,
}

/// What the engine has for all proposals of one look.
struct Engine<'a> {
    containers: &'a ContainerRuntime,
    machine: EngineMachine,
    allow_list: AllowListState,
    free_mb: Option<u64>,
}

pub(super) struct Proposal {
    hash: String,
    branch: String,
    commit: String,
    recipe: Recipe,
    plan: ImagePlan,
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
            survey: None,
            registries: None,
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
        let engine = match self.engine() {
            Ok(engine) => engine,
            Err(reason) => return DetectedEnvironment::without(reason),
        };
        let read = self.provider.as_ref().and_then(|provider| {
            let (commit, found) = provider
                .read_branch(&self.project_id, &self.project_folder, branch)
                .ok()?;
            let size = provider.source_size(&self.project_folder, &commit);
            Some((commit, found, size))
        });
        let Some((commit, found, size)) = read else {
            return DetectedEnvironment::without(MissingReason::RepositoryUnreadable);
        };
        let dependencies = dependencies_of(&found);
        let registries = termloop_teams_registry::named::NamedRegistries::of(&found);
        let files = Files::new(found);
        let docker_need = docker_need::docker_need(&files);
        let is_private = docker_need.as_ref().and_then(|_| self.is_private());
        if self.has_docker {
            engine.containers.ensure_docker_image();
        }
        let mut recipe = recognise(&files);
        let mut missing = recipe.missing.clone();
        missing.truncate(MISSING_MAX);
        let is_complete = recipe.is_complete();
        let is_possible = !recipe.impossible && !recipe.tools.is_empty();
        let has_nothing_to_build = recipe.tools.is_empty()
            && missing.is_empty()
            && size.is_some_and(|size| size.working_files == 0);
        let fingerprint = sha256_hex(
            registries
                .decides(json!([
                    image_hash(engine.containers, &recipe.image_plan()),
                    recipe.warm_up,
                    recipe.set_up,
                    recipe.hosts,
                    recipe.build,
                    missing,
                    has_nothing_to_build,
                ]))
                .to_string()
                .as_bytes(),
        );
        engine.containers.note_memory_guess(
            &self.project_id,
            is_possible.then(|| guessed_need(&recipe, size.as_ref()).per_run_mb),
        );
        recipe.missing.clear();
        let look = (branch.as_str(), commit.as_str(), size.as_ref());
        let proposal = is_possible
            .then(|| self.propose(&engine, look, recipe, RunEnvironmentSource::Recipe))
            .transpose();
        let proposal = match proposal {
            Ok(proposal) => proposal,
            Err(reason) => return DetectedEnvironment::without(reason),
        };
        let level = if has_nothing_to_build {
            RunEnvironmentSource::NothingToBuild
        } else {
            RunEnvironmentSource::General
        };
        let general = self.propose(&engine, look, Recipe::general(), level).ok();
        if proposal.is_none() && missing.is_empty() {
            missing.push(Missing::because(MissingReason::NothingRecognised));
        }
        DetectedEnvironment {
            proposal,
            missing,
            survey: Some(Survey {
                fingerprint,
                dependencies,
                is_complete,
                has_nothing_to_build,
                lost_image: self.saved.as_ref().is_some_and(|saved| {
                    saved.enabled
                        && saved.source.is_some()
                        && engine.containers.has_image(&saved.image) == Ok(false)
                }),
                general,
                commit,
                docker_need,
                is_private,
            }),
            registries: Some(registries),
        }
    }

    fn is_private(&self) -> Option<bool> {
        let repository = self
            .provider
            .as_ref()?
            .github_repository(&self.project_folder)?;
        self.facts_source.as_ref()?.repository_is_private(
            &termloop_providers::GitHubRepository::from_slug(&repository)?,
            PRIVACY_TIMEOUT,
        )
    }

    fn engine(&self) -> Result<Engine<'_>, MissingReason> {
        let unavailable = MissingReason::ContainerRuntimeUnavailable;
        let containers = self.containers.as_deref().ok_or(unavailable)?;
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
        containers.note_machine(Some(machine));
        Ok(Engine {
            containers,
            machine,
            allow_list,
            free_mb: containers.free_disk_mb(machine),
        })
    }

    fn propose(
        &self,
        engine: &Engine<'_>,
        (branch, commit, size): (&str, &str, Option<&SourceSize>),
        mut recipe: Recipe,
        source: RunEnvironmentSource,
    ) -> Result<Proposal, MissingReason> {
        let unavailable = MissingReason::ContainerRuntimeUnavailable;
        let Engine {
            containers,
            machine,
            allow_list,
            free_mb,
        } = *engine;
        let plan = recipe.image_plan();
        let image_hash = image_hash(containers, &plan);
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
        let mut environment = self.environment(branch, image, &mut recipe, machine);
        environment.source = Some(source);
        // Everything in it is this server's own, so this cannot happen; if it
        // does, nothing is proposed.
        if environment.problem().is_some() {
            return Err(MissingReason::NothingRecognised);
        }
        if free_mb.is_none() {
            recipe.notes.insert(Note::DiskUnknown);
        }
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
            json!([shown, image_hash, recipe.build, self.saved])
                .to_string()
                .as_bytes(),
        );
        // Advice, and no part of what is done.
        let need = self
            .measured
            .clone()
            .unwrap_or_else(|| guessed_need(&recipe, size));
        shown["sizing"] = json!(sizing::sizing(
            need,
            Some(machine),
            computer_memory_mb(),
            self.limits(machine).jobs_at_once,
        ));
        shown["hash"] = json!(hash);
        shown["commit"] = json!(commit);
        Ok(Proposal {
            hash,
            branch: branch.to_owned(),
            commit: commit.to_owned(),
            recipe,
            plan,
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
        let limits = self.limits(machine);
        let wanted_memory = recipe.memory_mb.iter().copied().max().unwrap_or_default();
        if limits.memory_mb < wanted_memory {
            recipe.notes.insert(Note::MemoryTight);
        }
        if recipe.compiles && limits.cpus < COMPILING_CPUS {
            recipe.notes.insert(Note::CpusTight);
        }
        let fetches = !recipe.warm_up.is_empty();
        limits.applied_to(ProjectRunEnvironment {
            enabled: true,
            image,
            network: RunNetwork::Internet,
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
            warm_up_commands: Some(recipe.warm_up.clone()),
            warm_up_network: Some(RunNetwork::Internet),
            warm_up_branch: Some(branch.to_owned()),
            cache_copy: Some(fetches),
            allowed_hosts: Some(vec![]),
            warm_up_allowed_hosts: Some(vec![]),
            ..ProjectRunEnvironment::unconfigured(&self.project_id)
        })
    }

    fn limits(&self, machine: EngineMachine) -> SharedRunLimits {
        limits::effective(self.chosen_limits.as_ref(), Some(machine))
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

/// Of the files a dependency cache is filled from.
fn dependencies_of(found: &TreeFiles) -> String {
    const LOCKFILES: [&str; 19] = [
        "package-lock.json",
        "npm-shrinkwrap.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "Cargo.lock",
        "uv.lock",
        "bun.lock",
        "bun.lockb",
        "poetry.lock",
        "Gemfile",
        "composer.json",
        "mix.exs",
        "Package.swift",
        "pubspec.yaml",
        "requirements.txt",
        "go.mod",
        "pom.xml",
        "build.gradle",
        "build.gradle.kts",
    ];
    let locked = found
        .blobs
        .iter()
        .filter(|(path, _)| {
            let name = path.rsplit('/').next().unwrap_or_default();
            LOCKFILES.contains(&name) || files::is_dotnet_file(name)
        })
        .collect::<Vec<_>>();
    sha256_hex(json!(locked).to_string().as_bytes())
}

fn guessed_need(recipe: &Recipe, size: Option<&SourceSize>) -> Need {
    let wanted = recipe.memory_mb.iter().copied().max();
    sizing::guess(
        wanted.unwrap_or(GENERAL_MEMORY_MB),
        recipe.tools.iter().filter_map(|tool| language(tool.name)),
        size,
    )
}

/// Of all that is in the image, also who runs there.
fn image_hash(containers: &ContainerRuntime, plan: &ImagePlan) -> String {
    let user = containers.image_user();
    sha256_hex(format!("{}LAYOUT {IMAGE_LAYOUT}\nUSER {user}\n", plan.text()).as_bytes())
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
        self.environment_detection(required_string(params, "projectId")?)
    }

    fn environment_detection(&self, project_id: String) -> Result<EnvironmentDetection, CoreError> {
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
            chosen_limits: self.store.shared_run_limits().copied(),
            facts_source: pool.facts_source.clone(),
            has_docker: self.gives_docker_to_jobs(&project_id),
            project_folder,
            project_id,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests;
